//! The provider's conversation ID, and what a run says it is doing.
mod support;
use SessionEventPayload::*;
use devpulse_core::*;
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use support::*;
use uuid::Uuid;

fn activity() -> Vec<SessionEventPayload> {
    vec![
        OutputAdded {
            text: "Reading the file".into(),
        },
        ToolStarted {
            call_id: "call-1".into(),
            tool: "Read".into(),
            target: "example.txt".into(),
        },
        ToolFinished {
            call_id: "call-1".into(),
            outcome: ToolOutcome::Succeeded,
        },
        UsageReported {
            input_tokens: 120,
            output_tokens: 45,
            cost_microusd: Some(1_200),
        },
        ErrorReported {
            message: "Rate limited".into(),
        },
    ]
}

fn events(session: &CodingSession, payloads: Vec<SessionEventPayload>) -> Vec<ProviderEvent> {
    payloads.into_iter().map(|p| event(session, p)).collect()
}

#[tokio::test]
async fn a_new_session_has_its_conversation_id_before_anything_is_sent() {
    let f = Fixture::new().await;
    let saved = f.prepare(None, start("Explain")).await;
    let session = f.snapshot(saved.session_id).await.session;
    let conversation = session.external_id.expect("no conversation ID was saved");
    assert!(Uuid::parse_str(&conversation).is_ok());
}

#[tokio::test]
async fn every_run_of_a_session_uses_its_own_conversation() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let first = f.start(&service).await;
    let other = f.start(&service).await;
    f.run(&service, first.id, CommandKind::Stop).await.unwrap();
    f.run(&service, first.id, resume("Again")).await.unwrap();

    let sent: Vec<_> = provider.script(|s| {
        let received = s.received.iter();
        received.map(|s| (s.id, s.external_id.clone())).collect()
    });
    assert!(first.external_id.is_some());
    assert_ne!(first.external_id, other.external_id);
    let (first, other) = ((first.id, first.external_id), (other.id, other.external_id));
    assert_eq!(sent, [first.clone(), other, first.clone(), first]);
}

#[tokio::test]
async fn activity_is_kept_in_order_once_and_changes_no_state() {
    let f = Fixture::new().await;
    let service = f.service(ScriptedProvider::durable());
    let session = f.start(&service).await;
    let before = f.history(session.id).await.len();
    let reported = events(&session, activity());
    for _ in 0..2 {
        service
            .ingest(session.id, session.run_id, reported.clone(), now())
            .await
            .unwrap();
    }
    let history = f.history(session.id).await;
    let recorded: Vec<_> = history[before..]
        .iter()
        .map(|e| e.payload.clone())
        .collect();
    assert_eq!(recorded, activity());
    let after = f.snapshot(session.id).await.session;
    assert_eq!(after.state, SessionState::AwaitingApproval);
    assert_eq!(after.outcome, session.outcome);
    assert_eq!(f.repo.list_approvals().await.unwrap().len(), 1);
}

#[tokio::test]
async fn an_ended_run_cannot_add_activity() {
    let f = Fixture::new().await;
    let service = f.service(ScriptedProvider::durable());
    let old = f.start(&service).await;
    f.run(&service, old.id, CommandKind::Stop).await.unwrap();
    let late = || service.ingest(old.id, old.run_id, events(&old, activity()), now());
    assert_eq!(late().await, Err(SessionError::Conflict));
    f.run(&service, old.id, resume("Again")).await.unwrap();
    assert_eq!(late().await, Err(SessionError::Conflict));
    let history = f.history(old.id).await;
    assert!(
        !history
            .iter()
            .any(|e| matches!(e.payload, OutputAdded { .. }))
    );
}

#[tokio::test]
async fn oversized_activity_is_refused_whole() {
    let f = Fixture::new().await;
    let service = f.service(ScriptedProvider::durable());
    let session = f.start(&service).await;
    let before = f.history(session.id).await;
    let tool = |call_id: usize, tool: usize, target: usize| ToolStarted {
        call_id: "c".repeat(call_id),
        tool: "t".repeat(tool),
        target: "é".repeat(target),
    };
    let finished = |length: usize| ToolFinished {
        call_id: "c".repeat(length),
        outcome: ToolOutcome::Failed,
    };
    let output = |length: usize| OutputAdded {
        text: "é".repeat(length),
    };
    let error = |length: usize| ErrorReported {
        message: "é".repeat(length),
    };
    for refused in [
        output(0),
        output(8_001),
        tool(0, 1, 1),
        tool(201, 1, 1),
        tool(1, 0, 1),
        tool(1, 201, 1),
        tool(1, 1, 1_025),
        finished(0),
        finished(201),
        error(0),
        error(2_001),
    ] {
        let batch = events(&session, vec![output(1), refused.clone()]);
        assert_eq!(
            service
                .ingest(session.id, session.run_id, batch, now())
                .await,
            Err(SessionError::InvalidInput),
            "{refused:?}"
        );
    }
    assert_eq!(f.history(session.id).await, before);

    let largest = vec![
        output(8_000),
        tool(200, 200, 1_024),
        finished(200),
        error(2_000),
    ];
    let largest = events(&session, largest);
    service
        .ingest(session.id, session.run_id, largest, now())
        .await
        .unwrap();
}

#[tokio::test]
async fn new_events_use_version_three_and_older_ones_stay_readable() {
    let f = Fixture::new().await;
    let service = f.service(ScriptedProvider::durable());
    let session = f.start(&service).await;
    let options = SqliteConnectOptions::new().filename(f.dir.path().join("sessions.db"));
    let pool = SqlitePool::connect_with(options).await.unwrap();
    sqlx::query("UPDATE session_events SET payload=json_set(payload,'$.schema_version',CASE seq WHEN 1 THEN 1 ELSE 2 END)")
        .execute(&pool)
        .await
        .unwrap();
    service
        .ingest(
            session.id,
            session.run_id,
            events(&session, activity()),
            now(),
        )
        .await
        .unwrap();

    let versions: Vec<_> = f
        .history(session.id)
        .await
        .iter()
        .map(|e| e.schema_version)
        .collect();
    assert_eq!(versions[..2], [1, 2]);
    assert_eq!(versions.last(), Some(&3));
    let mut cursor = f.snapshot(session.id).await.cursor;
    assert_eq!(cursor.schema_version, 3);
    cursor.schema_version = 2;
    assert_eq!(
        f.repo.page(f.project, cursor, 10).await,
        Err(SessionError::CursorReset)
    );
}
