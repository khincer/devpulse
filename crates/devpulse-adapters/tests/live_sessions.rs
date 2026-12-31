//! What a real session stores beyond a simulated one: its consent version, the change that a
//! request shows while it waits, and how all of it is removed.
#[path = "support/legacy.rs"]
mod legacy;
mod support;
use SessionProviderKind::{Claude, Simulation};
use devpulse_adapters::SqliteProjectRepository;
use devpulse_core::*;
use legacy::database_before;
use serde_json::json;
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use support::*;
use uuid::Uuid;

const SECRET: &str = "token-7f3a9c-never-in-the-log";
/// Every table that belongs to a session. Kept complete by `every_session_table_is_covered`.
const SESSION_TABLES: [&str; 5] = [
    "session_commands",
    "session_events",
    "session_approvals",
    "task_session_links",
    "session_approval_details",
];

struct Live {
    f: Fixture,
    provider: ScriptedProvider,
    service: SessionService<SqliteProjectRepository, ScriptedProvider>,
    pool: SqlitePool,
}

impl Live {
    async fn new() -> Self {
        let f = Fixture::new().await;
        allow_claude(&f, true).await.unwrap();
        let provider = ScriptedProvider::durable();
        provider.script(|s| s.claude = true);
        let service = f.service(provider.clone());
        let options = SqliteConnectOptions::new()
            .filename(f.dir.path().join("sessions.db"))
            .foreign_keys(true);
        let pool = SqlitePool::connect_with(options).await.unwrap();
        Self {
            f,
            provider,
            service,
            pool,
        }
    }

    /// A Claude session that waits for a request which shows a change.
    async fn waiting(&self) -> (CodingSession, ProviderEvent) {
        self.waiting_with(SECRET).await
    }

    /// Like [`Self::waiting`], for a change that contains this text.
    async fn waiting_with(&self, text: &str) -> (CodingSession, ProviderEvent) {
        let session = self.f.start(&self.service).await;
        let mut change = detail();
        change.before = Some(format!("old {text}"));
        change.after = format!("new {text}");
        let ask = asked(&session, "change", Some(change));
        self.ingest(&session, ask.clone()).await.unwrap();
        (session, ask)
    }

    async fn ingest(&self, s: &CodingSession, e: ProviderEvent) -> Result<(), SessionError> {
        self.f.repo.ingest(s.id, s.run_id, vec![e], now()).await
    }

    async fn stop(&self, session: &CodingSession) {
        self.f
            .run(&self.service, session.id, CommandKind::Stop)
            .await
            .unwrap();
    }

    async fn count(&self, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn answer(&self, ask: &ProviderEvent) {
        let answer = reply(request(ask), Decision::Once);
        self.f
            .run(&self.service, ask.session_id, answer)
            .await
            .unwrap();
    }

    /// Whether the text is anywhere in the database files, even in space that is free to reuse.
    fn on_disk(&self, text: &str) -> bool {
        ["sessions.db", "sessions.db-wal"].iter().any(|file| {
            let bytes = std::fs::read(self.f.dir.path().join(file)).unwrap();
            bytes.windows(text.len()).any(|w| w == text.as_bytes())
        })
    }

    /// Another trusted project with its own task and consent for Claude.
    async fn second_project(&self) -> (Uuid, Uuid, Uuid) {
        let (project, root) = (Uuid::new_v4(), "D:/second");
        let repo = &self.f.repo;
        repo.insert_project(&Project {
            id: project,
            name: "Second".into(),
            root_path: root.into(),
            trusted: true,
        })
        .await
        .unwrap();
        let input = TaskInput {
            title: "Task".into(),
            details: String::new(),
            status: TaskStatus::Todo,
            due_date: None,
            milestone_id: None,
            reminder: None,
        };
        let task = repo
            .save_project_task(project, None, None, input, now())
            .await
            .unwrap();
        let version = CLAUDE_DISCLOSURE_VERSION;
        let grant = repo
            .set_grant(project, Claude, true, root.into(), version)
            .await
            .unwrap();
        (project, task.id, grant.unwrap().generation)
    }

    async fn details(&self) -> i64 {
        self.count("session_approval_details").await
    }

    async fn shown(&self, ask: &ProviderEvent) -> SessionApproval {
        let id = request(ask).id;
        let snapshot = self.f.snapshot(ask.session_id).await;
        snapshot.approvals.into_iter().find(|a| a.id == id).unwrap()
    }
}

async fn allow_claude(f: &Fixture, enabled: bool) -> Option<SessionGrant> {
    let root = f.grant.root.clone();
    f.repo
        .set_grant(f.project, Claude, enabled, root, CLAUDE_DISCLOSURE_VERSION)
        .await
        .unwrap()
}

fn detail() -> ApprovalDetail {
    ApprovalDetail {
        tool: "Edit".into(),
        path: "src/config.ts".into(),
        before: Some(format!("old {SECRET}")),
        after: format!("new {SECRET}"),
        place: Some(EditPlace {
            line: 4,
            matches: 1,
            around: Some(UnchangedText {
                above: format!("above {SECRET}\n"),
                below: format!("\nbelow {SECRET}"),
            }),
        }),
        replace_all: false,
        creates_file: false,
        risks: vec![ApprovalRisk::RunsCode],
        expires_at: "2026-12-22T12:10:00Z".into(),
    }
}

fn asked(session: &CodingSession, id: &str, detail: Option<ApprovalDetail>) -> ProviderEvent {
    let mut approval = approval(session);
    approval.provider_request_id = id.into();
    approval.detail = detail;
    event(session, SessionEventPayload::ApprovalAsked { approval })
}

fn request(ask: &ProviderEvent) -> &SessionApproval {
    match &ask.payload {
        SessionEventPayload::ApprovalAsked { approval } => approval,
        other => panic!("not a request: {other:?}"),
    }
}

fn with_detail(ask: &ProviderEvent, detail: Option<ApprovalDetail>) -> ProviderEvent {
    let mut approval = request(ask).clone();
    approval.detail = detail;
    ProviderEvent {
        payload: SessionEventPayload::ApprovalAsked { approval },
        ..ask.clone()
    }
}

fn withdrawn(ask: &ProviderEvent, reason: WithdrawnReason) -> SessionEventPayload {
    SessionEventPayload::ApprovalWithdrawn {
        approval_id: request(ask).id,
        reason,
    }
}

fn state(state: SessionState, outcome: RunOutcome) -> SessionEventPayload {
    SessionEventPayload::StateChanged { state, outcome }
}

#[tokio::test]
async fn upgrading_keeps_sessions_approvals_and_simulation_consent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("released.db");
    let pool = database_before("0012", dir.path(), &path).await;
    let [
        project,
        session,
        approval,
        generation,
        run,
        asked,
        operation,
    ] = std::array::from_fn(|_| Uuid::new_v4());
    sqlx::query("INSERT INTO projects(id,name,root_path,trusted) VALUES(?,'Old','D:/old',1)")
        .bind(project.to_string())
        .execute(&pool)
        .await
        .unwrap();
    // The released version already had a Claude row type, so an unversioned one can exist.
    for provider in ["fake", "claude"] {
        sqlx::query("INSERT INTO session_grants VALUES(?,?,?,'D:/old')")
            .bind(project.to_string())
            .bind(provider)
            .bind(generation.to_string())
            .execute(&pool)
            .await
            .unwrap();
    }
    // Payloads as the released version wrote them.
    let old_approval = json!({
        "id": approval, "project_id": project, "session_id": session, "run_id": run,
        "revision": 1, "provider_request_id": "old", "action": "Inspect",
        "resources": ["a.txt"], "state": "pending"
    });
    sqlx::query("INSERT INTO coding_sessions VALUES(?,?,?)")
        .bind(session.to_string())
        .bind(project.to_string())
        .bind(
            json!({
                "id": session, "project_id": project, "run_id": run, "provider": "fake",
                "external_id": null, "root": "D:/old", "grant_generation": generation,
                "revision": 2, "state": "awaiting_approval", "outcome": "none"
            })
            .to_string(),
        )
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO session_approvals VALUES(?,?,?)")
        .bind(approval.to_string())
        .bind(session.to_string())
        .bind(old_approval.to_string())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO session_events(id,session_id,payload) VALUES(?,?,?)")
        .bind(asked.to_string())
        .bind(session.to_string())
        .bind(
            json!({
                "id": asked, "project_id": project, "session_id": session, "run_id": run,
                "seq": "1", "schema_version": 2, "operation_id": operation,
                "causation_id": null, "occurred_at": NOW,
                "payload": {"type": "approval_asked", "approval": old_approval}
            })
            .to_string(),
        )
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO session_commands VALUES(?,?,?,'old',?)")
        .bind(operation.to_string())
        .bind(session.to_string())
        .bind(Uuid::new_v4().to_string())
        .bind(
            json!({
                "id": operation, "project_id": project, "session_id": session, "run_id": run,
                "grant_generation": generation, "key": Uuid::new_v4(),
                "kind": {"kind": "start", "prompt": "Explain"}, "state": "acknowledged"
            })
            .to_string(),
        )
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let grant = repo.grant(project, Simulation).await.unwrap().unwrap();
    assert_eq!(grant.generation, generation);
    assert_eq!(repo.grant(project, Claude).await.unwrap(), None);

    let snapshot = repo.snapshot(project, session).await.unwrap();
    assert_eq!(snapshot.session.state, SessionState::AwaitingApproval);
    assert!(!snapshot.session.conversation_started);
    assert_eq!(snapshot.approvals[0].detail, None);
    let pending = repo.list_approvals().await.unwrap();
    assert_eq!(pending, snapshot.approvals);

    // Events stored under version 2 are read with a version 3 cursor.
    let mut cursor = snapshot.cursor;
    assert_eq!(cursor.schema_version, 3);
    cursor.after_seq = "0".into();
    let events = repo.page(project, cursor, 10).await.unwrap().events;
    assert_eq!(events[0].schema_version, 2);
    assert_eq!(
        events[0].payload,
        SessionEventPayload::ApprovalAsked {
            approval: pending[0].clone()
        }
    );
    // The old event is still recognized, and the old session can still be controlled.
    let again = ProviderEvent {
        id: asked,
        session_id: session,
        run_id: run,
        payload: events[0].payload.clone(),
    };
    repo.ingest(session, run, vec![again], now()).await.unwrap();
    let reply = repo
        .prepare(
            project,
            Simulation,
            Some(session),
            None,
            Uuid::new_v4(),
            generation,
            reply(&pending[0], Decision::Once),
            now(),
        )
        .await
        .unwrap();
    repo.mark_dispatching(reply.id).await.unwrap();
}

#[tokio::test]
async fn a_pending_request_shows_its_detail() {
    let live = Live::new().await;
    let (_, ask) = live.waiting().await;
    assert_eq!(live.shown(&ask).await, *request(&ask));
    let listed = live.f.repo.list_approvals().await.unwrap();
    assert!(listed.contains(request(&ask)));
    // Claiming the reply changes the revision, not what is shown.
    let grant = live.f.repo.grant(live.f.project, Claude).await.unwrap();
    let operation = live
        .f
        .repo
        .prepare(
            live.f.project,
            Claude,
            Some(ask.session_id),
            None,
            Uuid::new_v4(),
            grant.unwrap().generation,
            reply(request(&ask), Decision::Once),
            now(),
        )
        .await
        .unwrap();
    live.f.repo.mark_dispatching(operation.id).await.unwrap();
    assert_eq!(live.shown(&ask).await.detail, Some(detail()));
}

#[tokio::test]
async fn an_approval_detail_is_never_in_the_event_log() {
    let live = Live::new().await;
    let (session, ask) = live.waiting().await;
    let in_log = "SELECT COUNT(*) FROM session_events WHERE instr(payload,?)>0";
    let in_requests = "SELECT COUNT(*) FROM session_approvals WHERE instr(payload,?)>0";
    let in_details = "SELECT COUNT(*) FROM session_approval_details WHERE instr(payload,?)>0";
    let find = async |sql: &str| -> i64 {
        let query = sqlx::query_scalar(sql).bind(SECRET);
        query.fetch_one(&live.pool).await.unwrap()
    };
    assert_eq!(find(in_details).await, 1, "the string must be findable");
    assert_eq!(find(in_log).await, 0);
    assert_eq!(find(in_requests).await, 0);

    live.f
        .run(
            &live.service,
            session.id,
            reply(request(&ask), Decision::Once),
        )
        .await
        .unwrap();
    for sql in [in_log, in_requests, in_details] {
        assert_eq!(find(sql).await, 0, "{sql}");
    }
    let history = live.f.history(session.id).await;
    assert!(!serde_json::to_string(&history).unwrap().contains(SECRET));
}

#[tokio::test]
async fn answering_withdrawing_or_stopping_deletes_the_detail() {
    let live = Live::new().await;
    for decision in [Decision::Once, Decision::Reject] {
        let (session, ask) = live.waiting().await;
        assert_eq!(live.details().await, 1);
        live.f
            .run(&live.service, session.id, reply(request(&ask), decision))
            .await
            .unwrap();
        assert_eq!(live.details().await, 0, "answered");
        assert_eq!(live.shown(&ask).await.detail, None);
    }

    for reason in [
        WithdrawnReason::Expired,
        WithdrawnReason::ConnectionLost,
        WithdrawnReason::TargetChanged,
        WithdrawnReason::CheckFailed,
    ] {
        let (session, ask) = live.waiting().await;
        assert_eq!(live.details().await, 1);
        live.ingest(&session, event(&session, withdrawn(&ask, reason)))
            .await
            .unwrap();
        assert_eq!(live.details().await, 0, "withdrawn");
        live.stop(&session).await;
    }

    let (session, _) = live.waiting().await;
    live.stop(&session).await;
    assert_eq!(live.details().await, 0, "stopped");

    let (session, _) = live.waiting().await;
    let ended = event(&session, state(SessionState::Failed, RunOutcome::Failed));
    live.ingest(&session, ended).await.unwrap();
    assert_eq!(live.details().await, 0, "ended by itself");
}

#[tokio::test]
async fn an_unconfirmed_stop_deletes_the_detail() {
    let live = Live::new().await;
    let (session, ask) = live.waiting().await;
    live.provider.script(|s| s.fail_before = true);
    let stop = live.f.run(&live.service, session.id, CommandKind::Stop);
    assert_eq!(stop.await, Err(SessionError::Unavailable));
    assert_eq!(live.details().await, 0);
    let shown = live.shown(&ask).await;
    assert_eq!(shown.state, ApprovalState::Unavailable);
}

#[tokio::test]
async fn an_uncertain_answer_deletes_the_detail_for_good() {
    let live = Live::new().await;
    let (session, ask) = live.waiting().await;
    live.provider.script(|s| s.fail_before = true);
    let answer = reply(request(&ask), Decision::Once);
    assert_eq!(
        live.f.run(&live.service, session.id, answer).await,
        Err(SessionError::Unavailable)
    );
    assert_eq!(live.details().await, 0);

    // Even if the answer never arrived, nobody can judge a change that is no longer stored.
    live.provider.script(|s| s.fail_before = false);
    live.service.recover(now()).await.unwrap();
    let shown = live.shown(&ask).await;
    assert_eq!(
        (shown.state, shown.detail),
        (ApprovalState::Unavailable, None)
    );
}

#[tokio::test]
async fn losing_or_replacing_consent_deletes_the_detail() {
    let live = Live::new().await;
    for enabled in [false, true] {
        let (session, ask) = live.waiting().await;
        assert_eq!(live.details().await, 1);
        allow_claude(&live.f, enabled).await;
        assert_eq!(live.details().await, 0, "enabled: {enabled}");
        assert_eq!(live.shown(&ask).await.state, ApprovalState::Unavailable);
        live.stop(&session).await;
        allow_claude(&live.f, true).await;
    }
    live.waiting().await;
    live.f.repo.set_trust(live.f.project, false).await.unwrap();
    assert_eq!(live.details().await, 0, "untrusted");
}

#[tokio::test]
async fn a_redelivered_approval_with_detail_is_recorded_once() {
    let live = Live::new().await;
    let (session, ask) = live.waiting().await;
    let before = live.f.snapshot(session.id).await;
    live.ingest(&session, ask.clone()).await.unwrap();
    assert_eq!(live.f.snapshot(session.id).await, before);

    // While the request waits, a different change under the same identity is refused, and the
    // one on screen stays.
    let mut other = detail();
    other.after = "something else".into();
    for changed in [Some(other.clone()), None] {
        assert_eq!(
            live.ingest(&session, with_detail(&ask, changed)).await,
            Err(SessionError::Conflict)
        );
    }
    let mut renamed = ask.clone();
    if let SessionEventPayload::ApprovalAsked { approval } = &mut renamed.payload {
        approval.action = "Another action".into();
    }
    assert_eq!(
        live.ingest(&session, renamed.clone()).await,
        Err(SessionError::Conflict)
    );
    assert_eq!(live.f.snapshot(session.id).await, before);

    // Once it is closed nothing is left to compare the change with. The event is still known,
    // and its content does not come back.
    let closed = event(&session, withdrawn(&ask, WithdrawnReason::Expired));
    live.ingest(&session, closed).await.unwrap();
    let after = live.f.snapshot(session.id).await;
    for again in [ask.clone(), with_detail(&ask, Some(other))] {
        live.ingest(&session, again).await.unwrap();
    }
    assert_eq!(live.f.snapshot(session.id).await, after);
    assert_eq!(live.details().await, 0);
    assert_eq!(
        live.ingest(&session, renamed).await,
        Err(SessionError::Conflict)
    );
}

#[tokio::test]
async fn an_event_with_detail_over_the_limit_is_refused() {
    let live = Live::new().await;
    let session = live.f.start(&live.service).await;
    let sized = |before: usize, after: usize| {
        let mut detail = detail();
        // Two bytes and one character each: the limit counts bytes.
        detail.before = Some("é".repeat(before / 2));
        detail.after = "a".repeat(after);
        detail.place = None;
        asked(&session, "sized", Some(detail))
    };
    assert_eq!(
        live.ingest(&session, sized(24_000, 24_001)).await,
        Err(SessionError::InvalidInput)
    );
    assert_eq!(live.details().await, 0);
    let largest = sized(24_000, 24_000);
    live.ingest(&session, largest.clone()).await.unwrap();
    assert_eq!(live.shown(&largest).await, *request(&largest));
}

#[tokio::test]
async fn a_conversation_is_marked_started_once() {
    let live = Live::new().await;
    let session = live.f.start(&live.service).await;
    assert!(!session.conversation_started);
    let started = event(&session, SessionEventPayload::ConversationStarted);
    live.ingest(&session, started.clone()).await.unwrap();
    let marked = live.f.snapshot(session.id).await;
    assert!(marked.session.conversation_started);

    live.ingest(&session, started).await.unwrap();
    let another = event(&session, SessionEventPayload::ConversationStarted);
    live.ingest(&session, another).await.unwrap();
    assert_eq!(live.f.snapshot(session.id).await, marked);

    // A later run continues the same conversation.
    live.stop(&session).await;
    let resumed = live.f.run(&live.service, session.id, resume("Again")).await;
    let resumed = resumed.unwrap();
    assert!(resumed.conversation_started);
    let again = event(&resumed, SessionEventPayload::ConversationStarted);
    live.ingest(&resumed, again).await.unwrap();
    let events = live.f.history(session.id).await;
    let count = events
        .iter()
        .filter(|e| e.payload == SessionEventPayload::ConversationStarted)
        .count();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn an_active_session_cannot_be_deleted() {
    let live = Live::new().await;
    let (session, ask) = live.waiting().await;
    let project = live.f.project;
    for (active, outcome) in [
        (SessionState::AwaitingApproval, RunOutcome::None),
        (SessionState::Running, RunOutcome::None),
        (SessionState::Starting, RunOutcome::None),
        // Its processes may still run.
        (SessionState::Unknown, RunOutcome::Unknown),
    ] {
        if active != SessionState::AwaitingApproval {
            let changed = event(&session, state(active.clone(), outcome));
            live.ingest(&session, changed).await.unwrap();
        }
        let before = live.f.snapshot(session.id).await;
        assert_eq!(before.session.state, active);
        assert_eq!(
            live.f.repo.delete_session(project, session.id).await,
            Err(SessionError::Conflict)
        );
        assert_eq!(live.f.snapshot(session.id).await, before);
    }
    assert_eq!(live.shown(&ask).await.id, request(&ask).id);
}

#[tokio::test]
async fn deleting_a_session_removes_its_prompts_and_events() {
    let live = Live::new().await;
    let repo = &live.f.repo;
    let project = live.f.project;
    let (kept, _) = live.waiting().await;
    let mut before = vec![];
    for table in SESSION_TABLES {
        before.push(live.count(table).await);
    }
    let (session, _) = live.waiting().await;
    live.stop(&session).await;
    // Nothing should be left to cascade from, but a stray detail must not survive either.
    sqlx::query("INSERT INTO session_approval_details SELECT id,'{}' FROM session_approvals WHERE session_id=? LIMIT 1")
        .bind(session.id.to_string())
        .execute(&live.pool)
        .await
        .unwrap();
    let cursor = live.f.snapshot(kept.id).await.cursor;

    assert_eq!(
        repo.delete_session(Uuid::new_v4(), session.id).await,
        Err(SessionError::NotFound)
    );
    repo.delete_session(project, session.id).await.unwrap();
    assert_eq!(
        repo.snapshot(project, session.id).await,
        Err(SessionError::NotFound)
    );
    assert_eq!(
        repo.delete_session(project, session.id).await,
        Err(SessionError::NotFound)
    );
    for (table, before) in SESSION_TABLES.into_iter().zip(before) {
        assert_eq!(live.count(table).await, before, "{table}");
    }
    let broken = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(&live.pool)
        .await
        .unwrap();
    assert!(broken.is_empty());

    // The log keeps its position, so other sessions read on without a reset.
    let page = repo.page(project, cursor, 10).await.unwrap();
    assert!(page.events.is_empty());
    let output = SessionEventPayload::OutputAdded { text: "On".into() };
    live.ingest(&kept, event(&kept, output)).await.unwrap();
    let page = repo.page(project, page.cursor, 10).await.unwrap();
    assert_eq!(page.events.len(), 1);
}

#[tokio::test]
async fn every_session_table_is_covered() {
    let live = Live::new().await;
    let mut tables: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT m.name FROM sqlite_master m JOIN pragma_foreign_key_list(m.name) k \
         WHERE m.type='table' AND k.\"table\" IN('coding_sessions','session_approvals')",
    )
    .fetch_all(&live.pool)
    .await
    .unwrap();
    tables.sort();
    let mut known = SESSION_TABLES;
    known.sort();
    assert_eq!(tables, known);
}

#[tokio::test]
async fn expiry_deletes_only_settled_claude_sessions() {
    let live = Live::new().await;
    let f = &live.f;
    let simulation = f.service(ScriptedProvider::durable());
    let simulated = f.start(&simulation).await;
    f.run(&simulation, simulated.id, CommandKind::Stop)
        .await
        .unwrap();

    let mut expired = vec![];
    for (ended, outcome) in [
        (SessionState::Idle, RunOutcome::Succeeded),
        (SessionState::Interrupted, RunOutcome::Unknown),
        (SessionState::Failed, RunOutcome::Failed),
    ] {
        let session = f.start(&live.service).await;
        live.ingest(&session, event(&session, state(ended, outcome)))
            .await
            .unwrap();
        expired.push(session.id);
    }
    let (waiting, _) = live.waiting().await;
    let unknown = f.start(&live.service).await;
    let lost = event(&unknown, state(SessionState::Unknown, RunOutcome::Unknown));
    live.ingest(&unknown, lost).await.unwrap();
    // Started long ago, but used again after the limit.
    let recent = f.start(&live.service).await;
    let ended = event(&recent, state(SessionState::Idle, RunOutcome::Succeeded));
    f.repo
        .ingest(
            recent.id,
            recent.run_id,
            vec![ended],
            "2026-12-22T12:00:02Z".into(),
        )
        .await
        .unwrap();

    let expire = async |before: &str| f.repo.delete_expired_claude_sessions(before.into()).await;
    assert_eq!(expire("yesterday").await, Err(SessionError::InvalidInput));
    // A session that ended exactly at the limit is not older than it.
    assert_eq!(expire(NOW).await, Ok(0));
    // The same moment as 12:00:01Z, written with another offset.
    assert_eq!(expire("2026-12-22T06:00:01-06:00").await, Ok(3));
    let mut left: Vec<_> = f.repo.list_sessions(f.project, None).await.unwrap();
    left.retain(|s| !expired.contains(&s.id));
    let left: std::collections::HashSet<_> = left.iter().map(|s| s.id).collect();
    let kept = [simulated.id, waiting.id, unknown.id, recent.id];
    assert_eq!(left, kept.into());
    assert_eq!(
        f.repo.list_sessions(f.project, None).await.unwrap().len(),
        4
    );
    assert_eq!(live.details().await, 1);
}

#[tokio::test]
async fn deleted_text_is_erased_from_the_database_files() {
    let live = Live::new().await;
    let (_, ask) = live.waiting().await;
    assert!(live.on_disk(SECRET), "the text must be findable");
    live.answer(&ask).await;
    assert!(!live.on_disk(SECRET), "answered");

    // Also when the text has already moved from the write-ahead log to the main file.
    let (session, ask) = live.waiting().await;
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&live.pool)
        .await
        .unwrap();
    assert!(live.on_disk(SECRET));
    let gone = event(&session, withdrawn(&ask, WithdrawnReason::Expired));
    live.ingest(&session, gone).await.unwrap();
    assert!(!live.on_disk(SECRET), "withdrawn");
    live.stop(&session).await;

    live.waiting().await;
    assert!(live.on_disk(SECRET));
    live.f.repo.set_trust(live.f.project, false).await.unwrap();
    assert!(!live.on_disk(SECRET), "untrusted");
}

#[tokio::test]
async fn moving_a_project_erases_its_details() {
    let live = Live::new().await;
    live.waiting().await;
    assert!(live.on_disk(SECRET));
    let moved = tempfile::tempdir().unwrap();
    live.f
        .repo
        .relocate_project(live.f.project, moved.path())
        .await
        .unwrap();
    assert_eq!(live.details().await, 0);
    assert!(!live.on_disk(SECRET));
}

#[tokio::test]
async fn deleting_sessions_or_their_project_erases_prompts_and_details() {
    const PROMPT: &str = "prompt-51d0e2-private";
    let live = Live::new().await;
    let f = &live.f;
    let prepare = async || {
        let (session, _) = live.waiting().await;
        live.stop(&session).await;
        f.run(&live.service, session.id, resume(PROMPT))
            .await
            .unwrap();
        live.stop(&session).await;
        assert!(live.on_disk(PROMPT), "the prompt must be findable");
        session.id
    };
    let session = prepare().await;
    f.repo.delete_session(f.project, session).await.unwrap();
    assert!(!live.on_disk(PROMPT) && !live.on_disk(SECRET), "deleted");

    prepare().await;
    let later = "2027-01-01T00:00:00Z".to_owned();
    assert_eq!(f.repo.delete_expired_claude_sessions(later).await, Ok(1));
    assert!(!live.on_disk(PROMPT) && !live.on_disk(SECRET), "expired");

    prepare().await;
    f.repo.remove_project(f.project).await.unwrap();
    assert_eq!(live.details().await, 0);
    assert!(!live.on_disk(PROMPT) && !live.on_disk(SECRET), "removed");
}

#[tokio::test]
async fn a_reader_delays_erasing_but_never_the_answer() {
    let live = Live::new().await;
    let (_, ask) = live.waiting_with("first-text").await;
    let mut reader = live.pool.begin().await.unwrap();
    sqlx::query("SELECT COUNT(*) FROM session_approval_details")
        .fetch_one(&mut *reader)
        .await
        .unwrap();
    let started = std::time::Instant::now();
    live.answer(&ask).await;
    // Well under the five seconds that a connection normally waits for a lock.
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(live.shown(&ask).await.state, ApprovalState::Resolved);
    assert!(live.on_disk("first-text"), "the reader still needs it");

    reader.rollback().await.unwrap();
    let (_, next) = live.waiting_with("second-text").await;
    live.answer(&next).await;
    assert!(!live.on_disk("first-text") && !live.on_disk("second-text"));
}

#[tokio::test]
async fn opening_the_database_erases_what_a_reader_kept() {
    let live = Live::new().await;
    let (_, ask) = live.waiting().await;
    let mut reader = live.pool.begin().await.unwrap();
    sqlx::query("SELECT COUNT(*) FROM session_approval_details")
        .fetch_one(&mut *reader)
        .await
        .unwrap();
    live.answer(&ask).await;
    reader.rollback().await.unwrap();
    assert!(live.on_disk(SECRET));
    let path = live.f.dir.path().join("sessions.db");
    SqliteProjectRepository::open(&path).await.unwrap();
    assert!(!live.on_disk(SECRET));
}

#[tokio::test]
async fn a_restart_closes_a_waiting_request_and_deletes_its_detail() {
    let live = Live::new().await;
    let (session, ask) = live.waiting().await;
    // A new process knows nothing about the runs of the old one.
    let provider = ScriptedProvider::default();
    provider.script(|s| s.claude = true);
    let service = SessionService::awaiting_recovery(live.f.repo.clone(), provider);
    service.recover(now()).await.unwrap();
    let after = live.f.snapshot(session.id).await.session;
    assert_eq!(after.state, SessionState::Interrupted);
    assert_eq!(live.shown(&ask).await.state, ApprovalState::Unavailable);
    assert_eq!(live.details().await, 0);
    assert!(!live.on_disk(SECRET));
}

#[tokio::test]
async fn a_late_conversation_start_changes_nothing_but_the_mark() {
    let live = Live::new().await;
    for marked in [true, false] {
        let session = live.f.start(&live.service).await;
        let started = event(&session, SessionEventPayload::ConversationStarted);
        let repeated = event(&session, SessionEventPayload::ConversationStarted);
        if marked {
            for e in [&started, &repeated] {
                live.ingest(&session, e.clone()).await.unwrap();
            }
        }
        live.stop(&session).await;
        let before = live.f.snapshot(session.id).await;
        for e in [started, repeated] {
            live.ingest(&session, e).await.unwrap();
        }
        let after = live.f.snapshot(session.id).await;
        if marked {
            assert_eq!(after, before);
            continue;
        }
        let expected = CodingSession {
            conversation_started: true,
            // Once, although it was reported twice.
            revision: before.session.revision + 1,
            ..before.session
        };
        assert_eq!(after.session, expected);
    }
}

#[tokio::test]
async fn unreadable_rows_do_not_stop_expiry() {
    let live = Live::new().await;
    let mut ended = vec![];
    for _ in 0..6 {
        let session = live.f.start(&live.service).await;
        live.stop(&session).await;
        ended.push(session.id.to_string());
    }
    for (sql, id) in [
        (
            "UPDATE coding_sessions SET payload='broken' WHERE id=?",
            &ended[0],
        ),
        (
            "UPDATE coding_sessions SET payload=json_remove(payload,'$.state') WHERE id=?",
            &ended[1],
        ),
        (
            "UPDATE session_events SET payload='broken' WHERE session_id=?",
            &ended[2],
        ),
        (
            "UPDATE session_events SET payload=json_set(payload,'$.occurred_at','soon') WHERE session_id=?",
            &ended[3],
        ),
        (
            "UPDATE session_events SET payload=json_set(payload,'$.occurred_at',5) WHERE session_id=?",
            &ended[4],
        ),
    ] {
        sqlx::query(sql).bind(id).execute(&live.pool).await.unwrap();
    }
    let later = "2027-01-01T00:00:00Z".to_owned();
    let deleted = live.f.repo.delete_expired_claude_sessions(later).await;
    assert_eq!(deleted, Ok(1));
    let mut left: Vec<String> = sqlx::query_scalar("SELECT id FROM coding_sessions")
        .fetch_all(&live.pool)
        .await
        .unwrap();
    left.sort();
    ended.pop();
    ended.sort();
    assert_eq!(left, ended);
}

#[tokio::test]
async fn deletion_and_expiry_leave_another_project_alone() {
    let live = Live::new().await;
    let repo = &live.f.repo;
    let (second, task, generation) = live.second_project().await;
    let recent = || "2026-12-23T12:00:00Z".to_owned();
    let kind = start("Explain");
    let key = Uuid::new_v4();
    let operation = repo
        .prepare(
            second,
            Claude,
            None,
            Some(task),
            key,
            generation,
            kind,
            recent(),
        )
        .await
        .unwrap();
    let other = repo.snapshot(second, operation.session_id).await.unwrap();
    let ended = event(
        &other.session,
        state(SessionState::Idle, RunOutcome::Succeeded),
    );
    repo.ingest(
        other.session.id,
        other.session.run_id,
        vec![ended],
        recent(),
    )
    .await
    .unwrap();
    let read = async || {
        let snapshot = repo.snapshot(second, other.session.id).await.unwrap();
        let prompts = repo.prompts(second, other.session.id, None, 10).await;
        let mut cursor = snapshot.cursor.clone();
        cursor.after_seq = "0".into();
        let events = repo.page(second, cursor, 100).await.unwrap().events;
        (snapshot.session, prompts.unwrap(), events)
    };
    let before = read().await;

    let session = live.f.start(&live.service).await;
    live.stop(&session).await;
    assert_eq!(
        repo.delete_session(live.f.project, other.session.id).await,
        Err(SessionError::NotFound)
    );
    repo.delete_session(live.f.project, session.id)
        .await
        .unwrap();
    assert_eq!(read().await, before);

    let session = live.f.start(&live.service).await;
    live.stop(&session).await;
    let limit = "2026-12-23T00:00:00Z".to_owned();
    assert_eq!(repo.delete_expired_claude_sessions(limit).await, Ok(1));
    assert_eq!(read().await, before);
}

#[test]
fn debug_output_never_contains_the_proposed_change() {
    let session = CodingSession {
        id: Uuid::new_v4(),
        project_id: Uuid::new_v4(),
        run_id: Uuid::new_v4(),
        provider: Claude,
        external_id: None,
        root: String::new(),
        grant_generation: Uuid::new_v4(),
        revision: 1,
        state: SessionState::Running,
        outcome: RunOutcome::None,
        conversation_started: true,
    };
    let ask = asked(&session, "change", Some(detail()));
    let printed = format!("{ask:?} {ask:#?}");
    assert!(printed.contains("src/config.ts"));
    assert!(!printed.contains(SECRET));
}
