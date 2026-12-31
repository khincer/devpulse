//! Owns one session service for each provider and passes every command on to the provider that
//! the session was started with. Also decides whether Claude may be used at all.
use std::{collections::HashSet, ffi::OsStr, future::Future, pin::Pin, sync::Arc, time::Duration};

use chrono::{DateTime, TimeDelta, Utc};
use devpulse_core::*;
use tokio::time::sleep;
use uuid::Uuid;

use crate::{
    claude_readiness::{ClaudeReadiness, ReadinessState},
    run_slots::RunSlots,
    session_runtime::{can_quit, stop_active},
};

/// Whether this version of Devpulse lets users run Claude.
pub const LIVE_CLAUDE: bool = false;

/// How long a Claude session is kept after its last activity. The consent text promises it.
const RETENTION: TimeDelta = TimeDelta::days(30);

pub type ProviderService<R> = SessionService<R, Box<dyn SessionProvider>>;
type Checking = Pin<Box<dyn Future<Output = ClaudeReadiness> + Send>>;
/// Looks at the installed Claude Code, which starts it.
pub type ReadinessCheck = Box<dyn Fn() -> Checking + Send + Sync>;

/// What a command is for.
pub enum Target {
    /// A session that does not exist yet.
    New {
        provider: SessionProviderKind,
        task_id: Uuid,
    },
    /// The provider of an existing session is always the stored one.
    Session(Uuid),
}

/// What is certain after [`SessionHub::end_project`].
pub struct EndedProject {
    /// `Ok` if no provider has consent any more.
    pub consent: Result<(), SessionError>,
    /// `Ok` if every session is known to have stopped.
    pub stopped: Result<(), SessionError>,
}

pub struct SessionHub<R> {
    repository: R,
    /// At most one for each provider.
    services: Vec<Arc<ProviderService<R>>>,
    claude_open: bool,
    check_claude: ReadinessCheck,
    /// The live runs of every provider.
    runs: Vec<RunSlots>,
}

/// Whether Claude may be used: in a version that offers it, or for tests in a debug build with
/// its own data folder. The last two are the values of `DEVPULSE_DATA_DIR` and
/// `DEVPULSE_LIVE_CLAUDE`.
pub fn is_open(
    live: bool,
    debug_build: bool,
    data_dir: Option<&OsStr>,
    requested: Option<&OsStr>,
) -> bool {
    let isolated = data_dir.is_some_and(|folder| !folder.is_empty());
    live || (debug_build && isolated && requested == Some(OsStr::new("1")))
}

/// [`is_open`] for this process.
pub fn claude_is_open() -> bool {
    is_open(
        LIVE_CLAUDE,
        cfg!(debug_assertions),
        std::env::var_os("DEVPULSE_DATA_DIR").as_deref(),
        std::env::var_os("DEVPULSE_LIVE_CLAUDE").as_deref(),
    )
}

fn now() -> String {
    Utc::now().to_rfc3339()
}

impl<R: SessionRepository> SessionHub<R> {
    pub fn new(
        repository: R,
        services: Vec<Arc<ProviderService<R>>>,
        claude_open: bool,
        check_claude: ReadinessCheck,
        runs: Vec<RunSlots>,
    ) -> Self {
        Self {
            repository,
            services,
            claude_open,
            check_claude,
            runs,
        }
    }

    pub(crate) fn services(&self) -> &[Arc<ProviderService<R>>] {
        &self.services
    }

    fn service(&self, provider: SessionProviderKind) -> Result<&ProviderService<R>, SessionError> {
        let service = self.services.iter().find(|s| s.provider.kind() == provider);
        service.map(Arc::as_ref).ok_or(SessionError::Unavailable)
    }

    fn require_open(&self, provider: SessionProviderKind) -> Result<(), SessionError> {
        match provider {
            SessionProviderKind::Claude if !self.claude_open => Err(SessionError::GateClosed),
            _ => Ok(()),
        }
    }

    async fn provider_of(
        &self,
        project_id: Uuid,
        session_id: Uuid,
    ) -> Result<SessionProviderKind, SessionError> {
        let stored = self.repository.snapshot(project_id, session_id).await?;
        Ok(stored.session.provider)
    }

    /// See [`SessionService::execute_observed`]. Only starting and resuming need an open gate.
    pub async fn execute(
        &self,
        project_id: Uuid,
        target: Target,
        key: Uuid,
        kind: CommandKind,
        recorded: impl FnOnce(),
    ) -> Result<CodingSession, SessionError> {
        let (provider, task_id, session_id) = match target {
            Target::New { provider, task_id } => (provider, Some(task_id), None),
            Target::Session(id) => (self.provider_of(project_id, id).await?, None, Some(id)),
        };
        if matches!(kind, CommandKind::Start { .. } | CommandKind::Resume { .. }) {
            self.require_open(provider)?;
        }
        self.service(provider)?
            .execute_observed(project_id, task_id, session_id, key, kind, now(), recorded)
            .await
    }

    /// Passes a decision on and says what became of it. Repeating the key gives the same answer.
    #[allow(clippy::too_many_arguments)]
    pub async fn reply(
        &self,
        project_id: Uuid,
        session_id: Uuid,
        approval_id: Uuid,
        expected_revision: i32,
        key: Uuid,
        decision: Decision,
        recorded: impl FnOnce(),
    ) -> Result<ReplyOutcome, SessionError> {
        let kind = CommandKind::Reply {
            approval_id,
            expected_revision,
            decision,
        };
        let target = Target::Session(session_id);
        let sent = self.execute(project_id, target, key, kind, recorded).await;
        if let Err(error) = &sent
            && *error != SessionError::Conflict
        {
            return Err(error.clone());
        }
        let outcome = self.repository.reply_outcome(session_id, approval_id);
        match (sent, outcome.await?) {
            (Ok(_), Some(outcome)) => Ok(outcome),
            // Never taken for a success if the history does not say what happened.
            (Ok(_), None) => Err(SessionError::Unavailable),
            // It was too late: the request had already ended by itself.
            (Err(_), Some(outcome @ ReplyOutcome::NotApplied { .. })) => Ok(outcome),
            (Err(error), _) => Err(error),
        }
    }

    /// Gives the consent for one provider in the folder that `confirm` returns, and holds what
    /// comes with it until that is stored. Without a folder, the user declined and nothing changes.
    /// Returns the consent that counts now, so `None` means not enabled.
    ///
    /// Nobody is asked while the gate is closed, or about a disclosure other than the current one.
    pub async fn enable<G>(
        &self,
        project_id: Uuid,
        provider: SessionProviderKind,
        disclosure_version: i64,
        confirm: impl Future<Output = Result<Option<(String, G)>, SessionError>>,
    ) -> Result<Option<SessionGrant>, SessionError> {
        self.require_open(provider)?;
        if disclosure_version != provider.required_disclosure().unwrap_or(0) {
            return Err(SessionError::DisclosureOutdated);
        }
        let Some((root, _held)) = confirm.await? else {
            return self.repository.grant(project_id, provider).await;
        };
        // Refused if the project has another folder by now, or is no longer trusted.
        self.repository
            .set_grant(project_id, provider, true, root, disclosure_version)
            .await
    }

    /// Withdraws the consent for one provider and stops its sessions. Needs no open gate.
    pub async fn disable(
        &self,
        project_id: Uuid,
        provider: SessionProviderKind,
    ) -> Result<(), SessionError> {
        self.repository
            .set_grant(project_id, provider, false, String::new(), 0)
            .await?;
        stop_active(self.service(provider)?, project_id).await
    }

    /// Stops the sessions of every provider in a project. One that cannot be stopped does not
    /// keep the others running, but is reported.
    pub async fn stop_project(&self, project_id: Uuid) -> Result<(), SessionError> {
        let mut result = Ok(());
        for service in &self.services {
            if let Err(error) = stop_active(service, project_id).await {
                result = Err(error);
            }
        }
        result
    }

    /// Withdraws every consent for a project and stops its sessions.
    pub async fn end_project(&self, project_id: Uuid) -> EndedProject {
        let mut consent = Ok(());
        for service in &self.services {
            // First, so that nothing can start while the others stop.
            let provider = service.provider.kind();
            let withdrawn =
                self.repository
                    .set_grant(project_id, provider, false, String::new(), 0);
            if let Err(error) = withdrawn.await {
                consent = Err(error);
            }
        }
        let stopped = self.stop_project(project_id).await;
        EndedProject { consent, stopped }
    }

    /// Whether a project has a session that may be running, also if that cannot be read.
    pub async fn has_active(&self, project_id: Uuid) -> bool {
        for service in &self.services {
            let provider = service.provider.kind();
            let active = self.repository.active_sessions(provider, Some(project_id));
            if active.await != Ok(ActiveSessions::default()) {
                return true;
            }
        }
        false
    }

    /// Whether nothing is running any more. A session that cannot be read does not count by
    /// itself, or it would block this forever. If this process runs it, its run is live, and the
    /// runs of an earlier process ended with that process.
    pub async fn may_quit(&self) -> bool {
        for service in &self.services {
            let provider = service.provider.kind();
            match self.repository.active_sessions(provider, None).await {
                Ok(active) if can_quit(active.sessions.iter().map(|s| s.state.clone())) => {}
                _ => return false,
            }
        }
        !self.runs.iter().any(RunSlots::in_use)
    }

    /// Deletes a settled session.
    pub async fn delete(&self, project_id: Uuid, session_id: Uuid) -> Result<(), SessionError> {
        let provider = self.provider_of(project_id, session_id).await?;
        self.service(provider)?.delete(project_id, session_id).await
    }

    /// Settles what an earlier process left behind, then removes expired sessions. Starts no
    /// process. Call this once, before anything else can use the sessions.
    pub async fn start(&self, now: DateTime<Utc>) -> Result<(), SessionError> {
        let recovered = self.recover(now).await;
        let expired = self.remove_expired(now).await;
        recovered.and(expired.map(drop))
    }

    /// Removes the Claude sessions without activity for [`RETENTION`], and returns how many. The
    /// last stored event is the last activity, also when it only says that the run was cut off.
    ///
    /// This needs no turn: storage checks and deletes in one step, and only sessions that are
    /// settled, which one with a live run never is.
    async fn remove_expired(&self, now: DateTime<Utc>) -> Result<u64, SessionError> {
        let before = (now - RETENTION).to_rfc3339();
        let removed = self.repository.delete_expired_claude_sessions(before).await;
        if removed.is_err() {
            tracing::warn!("Expired Claude sessions could not be removed");
        }
        removed
    }

    /// Goes on removing expired sessions after [`Self::start`], and calls `removed` when there
    /// were any. A check that fails is made up for by the next one.
    pub async fn keep_removing_expired(
        &self,
        every: Duration,
        clock: impl Fn() -> DateTime<Utc>,
        removed: impl Fn(),
    ) {
        loop {
            sleep(every).await;
            if self
                .remove_expired(clock())
                .await
                .is_ok_and(|count| count > 0)
            {
                removed();
            }
        }
    }

    /// Finds out what became of the sessions of an earlier process. A provider whose sessions
    /// cannot be recovered stays blocked, without blocking the others.
    pub async fn recover(&self, now: DateTime<Utc>) -> Result<(), SessionError> {
        let mut result = Ok(());
        for service in &self.services {
            if let Err(error) = service.recover(now.to_rfc3339()).await {
                let provider = service.provider.kind().as_str();
                tracing::warn!(
                    provider,
                    "Session recovery failed; session controls stay blocked"
                );
                result = Err(error);
            }
        }
        result
    }

    /// Tries again where [`Self::recover`] failed. An error means that a provider is still blocked.
    pub async fn ensure_recovered(&self) -> Result<(), SessionError> {
        match self.blocked().await.is_empty() {
            true => Ok(()),
            false => Err(SessionError::Recovering),
        }
    }

    /// The providers that are still blocked after another try.
    async fn blocked(&self) -> Vec<SessionProviderKind> {
        let mut blocked = vec![];
        for service in &self.services {
            if service.ensure_recovered(now()).await.is_err() {
                blocked.push(service.provider.kind());
            }
        }
        blocked
    }

    /// The requests that wait for the user, without those of a blocked provider: they can be left
    /// from an earlier process.
    pub async fn approvals(&self) -> Result<Vec<SessionApproval>, SessionError> {
        let blocked = self.blocked().await;
        if blocked.len() == self.services.len() {
            return Err(SessionError::Recovering);
        }
        let mut waiting = self.repository.list_approvals().await?;
        if blocked.is_empty() {
            return Ok(waiting);
        }
        // A session that was deleted meanwhile, or cannot be read, is not listed here and has
        // nothing to answer. A storage error is passed on: it must not look like nothing waits.
        let mut answerable = HashSet::new();
        for service in &self.services {
            let provider = service.provider.kind();
            if !blocked.contains(&provider) {
                let active = self.repository.active_sessions(provider, None).await?;
                answerable.extend(active.sessions.into_iter().map(|session| session.id));
            }
        }
        waiting.retain(|approval| answerable.contains(&approval.session_id));
        Ok(waiting)
    }

    /// Whether Claude could be used now. Nothing is started while the gate is closed.
    pub async fn readiness(&self) -> ClaudeReadiness {
        if !self.claude_open {
            return ReadinessState::GateClosed.into();
        }
        (self.check_claude)().await
    }
}
