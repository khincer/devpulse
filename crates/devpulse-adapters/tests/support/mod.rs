//! Shared fixtures for session tests. The scripted provider keeps its own truth,
//! separate from the DevPulse activity log, so recovery cannot cheat.
#![allow(dead_code)]
use async_trait::async_trait;
use devpulse_adapters::SqliteProjectRepository;
use devpulse_core::*;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::Notify;
use uuid::Uuid;

pub const NOW: &str = "2026-12-22T12:00:00Z";

pub fn now() -> String {
    NOW.into()
}

pub fn start(prompt: &str) -> CommandKind {
    CommandKind::Start {
        prompt: prompt.into(),
    }
}

pub fn resume(prompt: &str) -> CommandKind {
    CommandKind::Resume {
        prompt: prompt.into(),
    }
}

pub fn reply(approval: &SessionApproval, decision: Decision) -> CommandKind {
    CommandKind::Reply {
        approval_id: approval.id,
        expected_revision: approval.revision,
        decision,
    }
}

pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub repo: SqliteProjectRepository,
    pub project: Uuid,
    pub task: Uuid,
    pub grant: SessionGrant,
}

impl Fixture {
    pub async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = SqliteProjectRepository::open(&dir.path().join("sessions.db"))
            .await
            .unwrap();
        let project = Uuid::new_v4();
        repo.insert_project(&Project {
            id: project,
            name: "Fixture".into(),
            root_path: dir.path().into(),
            trusted: true,
        })
        .await
        .unwrap();
        let task = repo
            .save_project_task(
                project,
                None,
                None,
                TaskInput {
                    title: "Task".into(),
                    details: String::new(),
                    status: TaskStatus::Todo,
                    due_date: None,
                    milestone_id: None,
                    reminder: None,
                },
                now(),
            )
            .await
            .unwrap()
            .id;
        let grant = repo
            .set_grant(
                project,
                SessionProviderKind::Simulation,
                true,
                dir.path().to_string_lossy().into(),
                0,
            )
            .await
            .unwrap()
            .unwrap();
        Self {
            dir,
            repo,
            project,
            task,
            grant,
        }
    }

    pub fn service<P: SessionProvider>(
        &self,
        provider: P,
    ) -> SessionService<SqliteProjectRepository, P> {
        SessionService::new(self.repo.clone(), provider)
    }

    pub async fn start<P: SessionProvider>(
        &self,
        service: &SessionService<SqliteProjectRepository, P>,
    ) -> CodingSession {
        service
            .execute(
                self.project,
                Some(self.task),
                None,
                Uuid::new_v4(),
                start("Explain"),
                now(),
            )
            .await
            .unwrap()
    }

    pub async fn run<P: SessionProvider>(
        &self,
        service: &SessionService<SqliteProjectRepository, P>,
        session: Uuid,
        kind: CommandKind,
    ) -> Result<CodingSession, SessionError> {
        service
            .execute(
                self.project,
                None,
                Some(session),
                Uuid::new_v4(),
                kind,
                now(),
            )
            .await
    }

    pub async fn prepare(&self, session: Option<Uuid>, kind: CommandKind) -> SessionOperation {
        let task = session.is_none().then_some(self.task);
        self.repo
            .prepare(
                self.project,
                SessionProviderKind::Simulation,
                session,
                task,
                Uuid::new_v4(),
                self.grant.generation,
                kind,
                now(),
            )
            .await
            .unwrap()
    }

    pub async fn snapshot(&self, session: Uuid) -> SessionSnapshot {
        self.repo.snapshot(self.project, session).await.unwrap()
    }

    pub async fn history(&self, session: Uuid) -> Vec<SessionEvent> {
        let mut cursor = self.snapshot(session).await.cursor;
        cursor.after_seq = "0".into();
        let mut events = vec![];
        loop {
            let page = self.repo.page(self.project, cursor, 2).await.unwrap();
            events.extend(page.events);
            cursor = page.cursor;
            if !page.has_more {
                return events;
            }
        }
    }
}

#[derive(Default)]
pub struct Script {
    pub durable: bool,
    /// How long starts and resumes may take, if not the default.
    pub launch_timeout: Option<std::time::Duration>,
    /// Acts as the Claude provider instead of the simulation.
    pub claude: bool,
    /// The action happens, but its acknowledgment never arrives.
    pub lose_ack: bool,
    /// The provider rejects before anything happens.
    pub fail_before: bool,
    pub fail_inspect: bool,
    /// Sessions whose truth query fails.
    pub fail_sessions: Vec<Uuid>,
    /// Sessions for which the provider answers with another session's event.
    pub corrupt_sessions: Vec<Uuid>,
    /// Starts, resumes and replies take effect, but the call never returns.
    pub hang_dispatch: bool,
    /// Sessions whose truth queries never return.
    pub hang_sessions: Vec<Uuid>,
    /// Skip real waiting: a hung call runs on a paused clock until it is dropped.
    pub skip_wait: bool,
    /// Extra payload returned by the next dispatch.
    pub inject: Option<SessionEventPayload>,
    pub effects: Vec<Uuid>,
    /// The session exactly as each dispatch received it.
    pub received: Vec<CodingSession>,
    operations: HashMap<Uuid, Vec<ProviderEvent>>,
    runs: HashMap<Uuid, Vec<ProviderEvent>>,
}

#[derive(Clone, Default)]
pub struct ScriptedProvider(pub Arc<Mutex<Script>>);

impl ScriptedProvider {
    pub fn durable() -> Self {
        let provider = Self::default();
        provider.script(|s| s.durable = true);
        provider
    }

    pub fn script<T>(&self, change: impl FnOnce(&mut Script) -> T) -> T {
        change(&mut self.0.lock().unwrap())
    }

    /// Never returns. The clock is paused only here, because database calls also use timers.
    async fn hang(&self) {
        struct Resume;
        impl Drop for Resume {
            fn drop(&mut self) {
                tokio::time::resume();
            }
        }
        let _resume = self.script(|s| s.skip_wait).then(|| {
            tokio::time::pause();
            Resume
        });
        std::future::pending().await
    }

    pub fn effects(&self) -> usize {
        self.script(|s| s.effects.len())
    }

    /// Something other than DevPulse resolved this run's permission.
    pub fn resolve_elsewhere(&self, session: &CodingSession, approval: Uuid) {
        self.script(|s| {
            let events = s.runs.get_mut(&session.id).unwrap();
            for payload in [
                SessionEventPayload::ApprovalResolved {
                    approval_id: approval,
                    decision: Decision::Once,
                },
                SessionEventPayload::StateChanged {
                    state: SessionState::Idle,
                    outcome: RunOutcome::Succeeded,
                },
            ] {
                events.push(event(session, payload));
            }
        });
    }
}

pub fn event(session: &CodingSession, payload: SessionEventPayload) -> ProviderEvent {
    ProviderEvent {
        id: Uuid::new_v4(),
        session_id: session.id,
        run_id: session.run_id,
        payload,
    }
}

pub fn approval(session: &CodingSession) -> SessionApproval {
    SessionApproval {
        id: Uuid::new_v4(),
        project_id: session.project_id,
        session_id: session.id,
        run_id: session.run_id,
        revision: 1,
        // Deliberately reused by every run.
        provider_request_id: "permission-1".into(),
        action: "Scripted inspection".into(),
        resources: vec!["example.txt".into()],
        state: ApprovalState::Pending,
        detail: None,
    }
}

#[async_trait]
impl SessionProvider for ScriptedProvider {
    fn kind(&self) -> SessionProviderKind {
        if self.script(|s| s.claude) {
            SessionProviderKind::Claude
        } else {
            SessionProviderKind::Simulation
        }
    }

    fn launch_timeout(&self) -> std::time::Duration {
        let limit = self.script(|s| s.launch_timeout);
        limit.unwrap_or(PROVIDER_TIMEOUT)
    }

    async fn dispatch(
        &self,
        operation: SessionOperation,
        session: CodingSession,
    ) -> Result<Vec<ProviderEvent>, SessionError> {
        let hang = self.script(|s| s.hang_dispatch) && !matches!(operation.kind, CommandKind::Stop);
        let result = self.script(|s| {
            if s.fail_before {
                return Err(SessionError::Unavailable);
            }
            let mut payloads = match &operation.kind {
                CommandKind::Start { .. } | CommandKind::Resume { .. } => {
                    s.runs.remove(&session.id);
                    vec![
                        SessionEventPayload::StateChanged {
                            state: SessionState::Running,
                            outcome: RunOutcome::None,
                        },
                        SessionEventPayload::ApprovalAsked {
                            approval: approval(&session),
                        },
                    ]
                }
                CommandKind::Reply {
                    approval_id,
                    decision,
                    ..
                } => vec![
                    SessionEventPayload::ApprovalResolved {
                        approval_id: *approval_id,
                        decision: decision.clone(),
                    },
                    SessionEventPayload::StateChanged {
                        state: SessionState::Idle,
                        outcome: if *decision == Decision::Once {
                            RunOutcome::Succeeded
                        } else {
                            RunOutcome::Denied
                        },
                    },
                ],
                CommandKind::Stop => vec![SessionEventPayload::StateChanged {
                    state: SessionState::Interrupted,
                    outcome: RunOutcome::Cancelled,
                }],
            };
            payloads.extend(s.inject.take());
            let events: Vec<_> = payloads.into_iter().map(|p| event(&session, p)).collect();
            s.effects.push(operation.id);
            s.received.push(session.clone());
            s.operations.insert(operation.id, events.clone());
            s.runs.entry(session.id).or_default().extend(events.clone());
            if s.lose_ack {
                return Err(SessionError::Unavailable);
            }
            Ok(events)
        });
        if hang {
            self.hang().await;
        }
        result
    }

    async fn inspect(
        &self,
        operation: SessionOperation,
        session: CodingSession,
    ) -> Result<ProviderTruth, SessionError> {
        if self.script(|s| s.hang_sessions.contains(&session.id)) {
            self.hang().await;
        }
        self.script(|s| {
            if s.fail_inspect {
                return Err(SessionError::Unavailable);
            }
            Ok(match s.operations.get(&operation.id) {
                Some(events) => ProviderTruth {
                    status: TruthStatus::Applied,
                    events: events.clone(),
                },
                None => ProviderTruth {
                    status: TruthStatus::NotDispatched,
                    events: vec![],
                },
            })
        })
    }

    async fn inspect_session(&self, session: CodingSession) -> Result<ProviderTruth, SessionError> {
        if self.script(|s| s.hang_sessions.contains(&session.id)) {
            self.hang().await;
        }
        self.script(|s| {
            if s.fail_sessions.contains(&session.id) {
                return Err(SessionError::Unavailable);
            }
            if s.corrupt_sessions.contains(&session.id) {
                let mut foreign = event(&session, SessionEventPayload::SessionCreated);
                foreign.session_id = Uuid::new_v4();
                return Ok(ProviderTruth {
                    status: TruthStatus::Applied,
                    events: vec![foreign],
                });
            }
            Ok(match s.runs.get(&session.id) {
                Some(events) => ProviderTruth {
                    status: TruthStatus::Applied,
                    events: events.clone(),
                },
                None => ProviderTruth {
                    status: TruthStatus::PermissionUnavailable,
                    events: vec![],
                },
            })
        })
    }

    fn permissions_durable(&self) -> bool {
        self.script(|s| s.durable)
    }
}

/// Stops one command beside its `prepare`, until the test lets it go on.
struct Pause {
    applies: fn(&CommandKind) -> bool,
    after: bool,
    reached: Arc<Notify>,
    go: Arc<Notify>,
}

impl Pause {
    async fn hold(&self) {
        self.reached.notify_one();
        self.go.notified().await;
    }
}

/// The real repository, with moments and failures that a test chooses.
#[derive(Clone)]
pub struct Interposed {
    pub repo: SqliteProjectRepository,
    pause: Arc<Mutex<Option<Pause>>>,
    /// The sessions of this provider cannot be recovered.
    broken: Arc<Mutex<Option<SessionProviderKind>>>,
    /// Sessions that cannot be read, and why.
    lost: Arc<Mutex<HashMap<Uuid, SessionError>>>,
    /// Active and expired sessions cannot be listed.
    unlisted: Arc<Mutex<bool>>,
}

impl Interposed {
    pub fn new(repo: &SqliteProjectRepository) -> Self {
        Self {
            repo: repo.clone(),
            pause: Arc::default(),
            broken: Arc::default(),
            lost: Arc::default(),
            unlisted: Arc::default(),
        }
    }

    /// Holds the next matching command right before or after it is prepared. Returns what tells
    /// that it is held, and what lets it go on.
    pub fn hold_next(
        &self,
        applies: fn(&CommandKind) -> bool,
        after: bool,
    ) -> (Arc<Notify>, Arc<Notify>) {
        let (reached, go) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        *self.pause.lock().unwrap() = Some(Pause {
            applies,
            after,
            reached: reached.clone(),
            go: go.clone(),
        });
        (reached, go)
    }

    pub fn lose(&self, session: &CodingSession, error: SessionError) {
        self.lost.lock().unwrap().insert(session.id, error);
    }

    pub fn find_again(&self, session: &CodingSession) {
        self.lost.lock().unwrap().remove(&session.id);
    }

    pub fn break_listing(&self, broken: bool) {
        *self.unlisted.lock().unwrap() = broken;
    }

    pub fn break_recovery_of(&self, provider: Option<SessionProviderKind>) {
        *self.broken.lock().unwrap() = provider;
    }
}

#[async_trait]
impl SessionRepository for Interposed {
    async fn grant(
        &self,
        p: Uuid,
        provider: SessionProviderKind,
    ) -> Result<Option<SessionGrant>, SessionError> {
        self.repo.grant(p, provider).await
    }
    async fn set_grant(
        &self,
        p: Uuid,
        provider: SessionProviderKind,
        enabled: bool,
        root: String,
        disclosure_version: i64,
    ) -> Result<Option<SessionGrant>, SessionError> {
        self.repo
            .set_grant(p, provider, enabled, root, disclosure_version)
            .await
    }
    async fn list_sessions(
        &self,
        p: Uuid,
        t: Option<Uuid>,
    ) -> Result<Vec<CodingSession>, SessionError> {
        self.repo.list_sessions(p, t).await
    }
    async fn link_task(&self, p: Uuid, t: Uuid, s: Uuid) -> Result<(), SessionError> {
        self.repo.link_task(p, t, s).await
    }
    async fn prepare(
        &self,
        p: Uuid,
        provider: SessionProviderKind,
        s: Option<Uuid>,
        t: Option<Uuid>,
        key: Uuid,
        g: Uuid,
        kind: CommandKind,
        now: String,
    ) -> Result<SessionOperation, SessionError> {
        let pause = self
            .pause
            .lock()
            .unwrap()
            .take_if(|pause| (pause.applies)(&kind));
        if let Some(pause) = &pause
            && !pause.after
        {
            pause.hold().await;
        }
        let prepared = self
            .repo
            .prepare(p, provider, s, t, key, g, kind, now)
            .await;
        if let Some(pause) = &pause
            && pause.after
        {
            pause.hold().await;
        }
        prepared
    }
    async fn mark_dispatching(&self, id: Uuid) -> Result<(), SessionError> {
        self.repo.mark_dispatching(id).await
    }
    async fn apply(
        &self,
        id: Uuid,
        events: Vec<ProviderEvent>,
        now: String,
    ) -> Result<(), SessionError> {
        self.repo.apply(id, events, now).await
    }
    async fn ingest(
        &self,
        session: Uuid,
        run: Uuid,
        events: Vec<ProviderEvent>,
        now: String,
    ) -> Result<(), SessionError> {
        self.repo.ingest(session, run, events, now).await
    }
    async fn cancel_prepared(&self, id: Uuid, now: String) -> Result<(), SessionError> {
        self.repo.cancel_prepared(id, now).await
    }
    async fn mark_not_dispatched(&self, id: Uuid, now: String) -> Result<(), SessionError> {
        self.repo.mark_not_dispatched(id, now).await
    }
    async fn mark_uncertain(&self, id: Uuid, now: String) -> Result<(), SessionError> {
        self.repo.mark_uncertain(id, now).await
    }
    async fn pending_operations(
        &self,
        provider: SessionProviderKind,
    ) -> Result<Vec<SessionOperation>, SessionError> {
        self.repo.pending_operations(provider).await
    }
    async fn active_sessions(
        &self,
        provider: SessionProviderKind,
        p: Option<Uuid>,
    ) -> Result<ActiveSessions, SessionError> {
        if *self.unlisted.lock().unwrap() {
            return Err(SessionError::Storage);
        }
        let mut active = self.repo.active_sessions(provider, p).await?;
        let lost = self.lost.lock().unwrap();
        let listed = active.sessions.len();
        active.sessions.retain(|s| !lost.contains_key(&s.id));
        active.unreadable += listed - active.sessions.len();
        Ok(active)
    }
    async fn reconcile_session(
        &self,
        id: Uuid,
        truth: ProviderTruth,
        now: String,
    ) -> Result<(), SessionError> {
        let broken = *self.broken.lock().unwrap();
        if let Some(provider) = broken {
            let active = self.repo.active_sessions(provider, None).await?;
            if active.sessions.iter().any(|s| s.id == id) {
                return Err(SessionError::Storage);
            }
        }
        self.repo.reconcile_session(id, truth, now).await
    }
    async fn snapshot(&self, p: Uuid, s: Uuid) -> Result<SessionSnapshot, SessionError> {
        let lost = self.lost.lock().unwrap().get(&s).cloned();
        match lost {
            Some(error) => Err(error),
            None => self.repo.snapshot(p, s).await,
        }
    }
    async fn page(
        &self,
        p: Uuid,
        c: SessionCursor,
        limit: u32,
    ) -> Result<SessionPage, SessionError> {
        self.repo.page(p, c, limit).await
    }
    async fn prompts(
        &self,
        p: Uuid,
        s: Uuid,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<SessionPromptPage, SessionError> {
        self.repo.prompts(p, s, after, limit).await
    }
    async fn titles(&self, p: Uuid) -> Result<Vec<SessionTitle>, SessionError> {
        self.repo.titles(p).await
    }
    async fn list_approvals(&self) -> Result<Vec<SessionApproval>, SessionError> {
        self.repo.list_approvals().await
    }
    async fn reply_outcome(
        &self,
        s: Uuid,
        approval: Uuid,
    ) -> Result<Option<ReplyOutcome>, SessionError> {
        self.repo.reply_outcome(s, approval).await
    }
    async fn delete_session(&self, p: Uuid, s: Uuid) -> Result<(), SessionError> {
        self.repo.delete_session(p, s).await
    }
    async fn delete_expired_claude_sessions(&self, before: String) -> Result<u64, SessionError> {
        if *self.unlisted.lock().unwrap() {
            return Err(SessionError::Storage);
        }
        self.repo.delete_expired_claude_sessions(before).await
    }
}
