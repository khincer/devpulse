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
        let session = self.f.start(&self.service).await;
        let ask = asked(&session, "change", Some(detail()));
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
