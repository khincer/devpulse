use crate::*;
use std::{
    collections::HashMap,
    future::Future,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{MutexGuard, RwLock, oneshot, watch};
use uuid::Uuid;

/// How long a provider may take to answer, unless [`SessionProvider::launch_timeout`] says more.
pub const PROVIDER_TIMEOUT: Duration = Duration::from_secs(5);
/// Milliseconds between attempts to save a report. A run reports its end only once.
const STORAGE_RETRIES: [u64; 4] = [100, 200, 400, 800];

async fn bounded<T>(
    limit: Duration,
    request: impl Future<Output = Result<T, SessionError>>,
) -> Result<T, SessionError> {
    tokio::time::timeout(limit, request)
        .await
        .unwrap_or(Err(SessionError::Unavailable))
}

/// One command at a time per session. A waiting stop cuts short the provider call that
/// holds the turn, so nothing that call returns can be applied after the stop.
#[derive(Default)]
struct SessionTurn {
    turn: tokio::sync::Mutex<()>,
    waiting_stops: watch::Sender<usize>,
}

impl SessionTurn {
    async fn take(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().await
    }

    async fn take_for_stop(&self) -> MutexGuard<'_, ()> {
        struct Waiting<'a>(&'a watch::Sender<usize>);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.send_modify(|stops| *stops -= 1);
            }
        }
        self.waiting_stops.send_modify(|stops| *stops += 1);
        let _waiting = Waiting(&self.waiting_stops);
        self.turn.lock().await
    }

    /// Like [`bounded`], but gives up as soon as a stop is waiting. The caller must treat
    /// that like a timeout: the provider may or may not have acted.
    async fn unless_stopped<T>(
        &self,
        limit: Duration,
        request: impl Future<Output = Result<T, SessionError>>,
    ) -> Result<T, SessionError> {
        let mut stops = self.waiting_stops.subscribe();
        tokio::select! {
            biased;
            _ = stops.wait_for(|stops| *stops > 0) => Err(SessionError::Unavailable),
            result = bounded(limit, request) => result,
        }
    }
}

/// Something a run did outside any command. The run waits for `recorded` before it goes on.
pub struct RunReport {
    pub project_id: Uuid,
    pub session_id: Uuid,
    pub run_id: Uuid,
    pub events: Vec<ProviderEvent>,
    pub recorded: oneshot::Sender<Result<(), SessionError>>,
}

pub struct SessionService<R, P> {
    pub repository: R,
    pub provider: P,
    turns: Mutex<HashMap<Uuid, Weak<SessionTurn>>>,
    /// Held shared by every command except stop, and exclusively by a recovery pass.
    /// Always taken before a session's turn.
    recovery: RwLock<()>,
    recovered: AtomicBool,
}

impl<R: SessionRepository, P: SessionProvider> SessionService<R, P> {
    pub fn new(repository: R, provider: P) -> Self {
        Self {
            repository,
            provider,
            turns: Mutex::default(),
            recovery: RwLock::new(()),
            recovered: AtomicBool::new(true),
        }
    }

    /// For startup: everything except stop is refused until one recovery pass succeeds.
    pub fn awaiting_recovery(repository: R, provider: P) -> Self {
        Self {
            recovered: AtomicBool::new(false),
            ..Self::new(repository, provider)
        }
    }

    fn turn(&self, session_id: Uuid) -> Arc<SessionTurn> {
        let mut turns = self.turns.lock().unwrap_or_else(|e| e.into_inner());
        turns.retain(|_, turn| turn.strong_count() > 0);
        turns
            .get(&session_id)
            .and_then(Weak::upgrade)
            .unwrap_or_else(|| {
                let turn = Arc::new(SessionTurn::default());
                turns.insert(session_id, Arc::downgrade(&turn));
                turn
            })
    }

    pub async fn execute(
        &self,
        project_id: Uuid,
        task_id: Option<Uuid>,
        session_id: Option<Uuid>,
        key: Uuid,
        kind: CommandKind,
        now: String,
    ) -> Result<CodingSession, SessionError> {
        self.execute_observed(project_id, task_id, session_id, key, kind, now, || {})
            .await
    }

    /// Like [`Self::execute`], but calls `recorded` once the command is stored and claimed,
    /// before the provider is asked, so a slow start can already be shown and stopped.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_observed(
        &self,
        project_id: Uuid,
        task_id: Option<Uuid>,
        session_id: Option<Uuid>,
        key: Uuid,
        kind: CommandKind,
        now: String,
        recorded: impl FnOnce(),
    ) -> Result<CodingSession, SessionError> {
        let stop = matches!(kind, CommandKind::Stop);
        let _launches = if stop {
            None
        } else {
            self.recover_once(&now).await?;
            Some(self.recovery.read().await)
        };
        let generation = self
            .repository
            .grant(project_id, self.provider.kind())
            .await?
            .map_or(Uuid::nil(), |grant| grant.generation);
        let prepare = || {
            self.repository.prepare(
                project_id,
                self.provider.kind(),
                session_id,
                task_id,
                key,
                generation,
                kind.clone(),
                now.clone(),
            )
        };
        let id = match session_id {
            Some(id) => id,
            None => prepare().await?.session_id,
        };
        let turn = self.turn(id);
        let _turn = if stop {
            // Only a stop for a real session of this project may interrupt anything.
            self.repository.snapshot(project_id, id).await?;
            turn.take_for_stop().await
        } else {
            turn.take().await
        };
        // For a start, this reads back what happened to its intent while it waited.
        let operation = prepare().await?;
        if operation.session_id != id {
            // The session was stopped and deleted meanwhile, which freed the key. What was just
            // prepared is a second session that nobody asked for.
            self.discard(&operation, now).await?;
            return Err(SessionError::Conflict);
        }
        match operation.state {
            CommandState::Acknowledged => return self.current(&operation).await,
            CommandState::Prepared => {}
            _ => return Err(SessionError::Conflict),
        }
        let session = self.current(&operation).await?;
        if session.state.is_settled() || session.run_id != operation.run_id {
            // A new session can be stopped before its start gets the first turn.
            self.repository.cancel_prepared(operation.id, now).await?;
            return Err(SessionError::Conflict);
        }
        if let Err(error) = self.repository.mark_dispatching(operation.id).await {
            // Nothing was sent, so do not leave an intent for a later pass to find.
            self.repository.cancel_prepared(operation.id, now).await?;
            return Err(error);
        }
        recorded();
        let session = self.current(&operation).await?;
        let dispatch = self.provider.dispatch(operation.clone(), session);
        let limit = match kind {
            CommandKind::Start { .. } | CommandKind::Resume { .. } => {
                self.provider.launch_timeout()
            }
            _ => PROVIDER_TIMEOUT,
        };
        let answer = if stop {
            bounded(limit, dispatch).await
        } else {
            turn.unless_stopped(limit, dispatch).await
        };
        let result = match answer {
            Ok(events) => {
                self.repository
                    .apply(operation.id, events, now.clone())
                    .await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            self.repository.mark_uncertain(operation.id, now).await?;
            return Err(error);
        }
        self.current(&operation).await
    }

    /// Records what a run reported by itself. Waits for the command that holds the session,
    /// so nothing is recorded before the start that caused it. Retries a storage failure a few
    /// times; recorded events are skipped, so nothing is recorded twice.
    pub async fn ingest(
        &self,
        session_id: Uuid,
        run_id: Uuid,
        events: Vec<ProviderEvent>,
        now: String,
    ) -> Result<(), SessionError> {
        let attempt = async || {
            let turn = self.turn(session_id);
            let _turn = turn.take().await;
            self.repository
                .ingest(session_id, run_id, events.clone(), now.clone())
                .await
        };
        for delay in STORAGE_RETRIES {
            match attempt().await {
                Err(SessionError::Storage) => {
                    tokio::time::sleep(Duration::from_millis(delay)).await
                }
                result => return result,
            }
        }
        attempt().await
    }

    /// Deletes a settled session. Waits for the command that holds it, so that none can find it
    /// gone halfway.
    pub async fn delete(&self, project_id: Uuid, session_id: Uuid) -> Result<(), SessionError> {
        let listed = self.repository.snapshot(project_id, session_id).await?;
        if !listed.session.state.is_settled() {
            // Refused at once, because its start can hold the turn for long.
            return Err(SessionError::Conflict);
        }
        let turn = self.turn(session_id);
        let _turn = turn.take().await;
        self.repository.delete_session(project_id, session_id).await
    }

    /// Removes a session whose start was only prepared, with its prompt.
    async fn discard(&self, operation: &SessionOperation, now: String) -> Result<(), SessionError> {
        let turn = self.turn(operation.session_id);
        let _turn = turn.take().await;
        self.repository.cancel_prepared(operation.id, now).await?;
        self.repository
            .delete_session(operation.project_id, operation.session_id)
            .await
    }

    pub async fn recover(&self, now: String) -> Result<(), SessionError> {
        let _recovery = self.recovery.write().await;
        self.reconcile(&now).await
    }

    /// Retries a failed startup recovery; does nothing once a pass has succeeded.
    pub async fn ensure_recovered(&self, now: String) -> Result<(), SessionError> {
        self.recover_once(&now).await
    }

    async fn recover_once(&self, now: &str) -> Result<(), SessionError> {
        if self.recovered.load(Ordering::Acquire) {
            return Ok(());
        }
        let _recovery = self.recovery.write().await;
        if self.recovered.load(Ordering::Acquire) {
            return Ok(());
        }
        self.reconcile(now)
            .await
            .map_err(|_| SessionError::Recovering)
    }

    async fn current(&self, operation: &SessionOperation) -> Result<CodingSession, SessionError> {
        Ok(self
            .repository
            .snapshot(operation.project_id, operation.session_id)
            .await?
            .session)
    }

    /// Asks the provider what happened. Never dispatches. Bad provider answers only
    /// affect their own session; storage failures abort the pass, and a session that cannot be
    /// read fails it once the others are done. Stops can run between
    /// and during these queries, so each item is read again once its turn is held.
    async fn reconcile(&self, now: &str) -> Result<(), SessionError> {
        let kind = self.provider.kind();
        for listed in self.repository.pending_operations(kind).await? {
            let id = listed.id;
            let turn = self.turn(listed.session_id);
            let _turn = turn.take().await;
            let pending = self.repository.pending_operations(kind).await?;
            let Some(operation) = pending.into_iter().find(|o| o.id == id) else {
                continue;
            };
            let session = self.current(&operation).await?;
            if operation.state == CommandState::Prepared {
                self.repository.cancel_prepared(id, now.into()).await?;
                continue;
            }
            if session.state.is_settled() {
                // The run was stopped first; its earlier events must not revive it.
                self.repository.mark_uncertain(id, now.into()).await?;
                continue;
            }
            let inspect = self.provider.inspect(operation, session);
            match turn.unless_stopped(PROVIDER_TIMEOUT, inspect).await {
                Ok(truth) if truth.status == TruthStatus::Applied => {
                    match self.repository.apply(id, truth.events, now.into()).await {
                        Err(SessionError::Storage) => return Err(SessionError::Storage),
                        Err(_) => self.repository.mark_uncertain(id, now.into()).await?,
                        Ok(()) => {}
                    }
                }
                // A process-local provider also "never saw" actions it forgot in a restart.
                Ok(truth)
                    if truth.status == TruthStatus::NotDispatched
                        && self.provider.permissions_durable() =>
                {
                    self.repository.mark_not_dispatched(id, now.into()).await?
                }
                _ => self.repository.mark_uncertain(id, now.into()).await?,
            }
        }
        let active = self.repository.active_sessions(kind, None).await?;
        for listed in active.sessions {
            let id = listed.id;
            let turn = self.turn(id);
            let _turn = turn.take().await;
            let active = self.repository.active_sessions(kind, None).await?.sessions;
            let Some(session) = active.into_iter().find(|s| s.id == id) else {
                continue;
            };
            let unknown = || ProviderTruth {
                status: TruthStatus::Unknown,
                events: vec![],
            };
            let truth = turn
                .unless_stopped(PROVIDER_TIMEOUT, self.provider.inspect_session(session))
                .await
                .unwrap_or_else(|_| unknown());
            match self
                .repository
                .reconcile_session(id, truth, now.into())
                .await
            {
                Err(SessionError::Storage) => return Err(SessionError::Storage),
                Err(_) => {
                    self.repository
                        .reconcile_session(id, unknown(), now.into())
                        .await?
                }
                Ok(()) => {}
            }
        }
        if active.unreadable > 0 {
            // Any of them may have a run that nobody has asked about.
            return Err(SessionError::Storage);
        }
        self.recovered.store(true, Ordering::Release);
        Ok(())
    }
}
