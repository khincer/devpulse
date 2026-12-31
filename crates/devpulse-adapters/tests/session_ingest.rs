//! Events a running provider reports after its command has returned.
mod support;
use devpulse_core::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use support::*;
use uuid::Uuid;

fn state(state: SessionState, outcome: RunOutcome) -> SessionEventPayload {
    SessionEventPayload::StateChanged { state, outcome }
}

fn asked(session: &CodingSession, request: &str) -> (Uuid, ProviderEvent) {
    let mut approval = approval(session);
    approval.provider_request_id = request.into();
    let id = approval.id;
    (
        id,
        event(session, SessionEventPayload::ApprovalAsked { approval }),
    )
}

fn withdrawn(approval_id: Uuid) -> SessionEventPayload {
    SessionEventPayload::ApprovalWithdrawn {
        approval_id,
        reason: WithdrawnReason::Expired,
    }
}

async fn ingest(
    f: &Fixture,
    s: &CodingSession,
    events: Vec<ProviderEvent>,
) -> Result<(), SessionError> {
    f.repo.ingest(s.id, s.run_id, events, now()).await
}

#[tokio::test]
async fn reported_events_are_recorded_once_and_in_order() {
    let f = Fixture::new().await;
    let session = f.start(&f.service(ScriptedProvider::durable())).await;
    let before = f.history(session.id).await.len();
    let (id, ask) = asked(&session, "second");
    let events = vec![
        event(&session, state(SessionState::Running, RunOutcome::None)),
        ask,
    ];
    ingest(&f, &session, events.clone()).await.unwrap();
    let after = f.snapshot(session.id).await;
    ingest(&f, &session, events.clone()).await.unwrap();
    assert_eq!(f.snapshot(session.id).await, after);

    let history = f.history(session.id).await;
    let recorded: Vec<_> = history[before..].iter().map(|e| e.id).collect();
    assert_eq!(recorded, [events[0].id, events[1].id]);
    assert_eq!(after.session.state, SessionState::AwaitingApproval);
    assert!(after.approvals.iter().any(|a| a.id == id));

    let mut changed = events[0].clone();
    changed.payload = state(SessionState::Idle, RunOutcome::Succeeded);
    assert_eq!(
        ingest(&f, &session, vec![changed]).await,
        Err(SessionError::Conflict)
    );
}

#[tokio::test]
async fn one_bad_event_rejects_the_whole_report() {
    let f = Fixture::new().await;
    let session = f.start(&f.service(ScriptedProvider::durable())).await;
    let before = f.snapshot(session.id).await;
    let mut foreign = event(&session, state(SessionState::Idle, RunOutcome::Succeeded));
    foreign.session_id = Uuid::new_v4();
    let good = event(&session, state(SessionState::Running, RunOutcome::None));
    assert_eq!(
        ingest(&f, &session, vec![good, foreign]).await,
        Err(SessionError::Conflict)
    );
    assert_eq!(f.snapshot(session.id).await, before);
}

#[tokio::test]
async fn a_report_cannot_claim_a_users_decision_or_a_command_result() {
    let f = Fixture::new().await;
    let session = f.start(&f.service(ScriptedProvider::durable())).await;
    let pending = f.repo.list_approvals().await.unwrap().remove(0);
    for payload in [
        SessionEventPayload::ApprovalResolved {
            approval_id: pending.id,
            decision: Decision::Once,
        },
        SessionEventPayload::CommandChanged {
            operation_id: Uuid::new_v4(),
            state: CommandState::Acknowledged,
        },
    ] {
        assert_eq!(
            ingest(&f, &session, vec![event(&session, payload)]).await,
            Err(SessionError::InvalidInput)
        );
    }
    assert_eq!(f.repo.list_approvals().await.unwrap(), [pending]);
}

#[tokio::test]
async fn events_from_an_ended_or_replaced_run_are_rejected() {
    let f = Fixture::new().await;
    let service = f.service(ScriptedProvider::durable());
    let session = f.start(&service).await;
    f.run(&service, session.id, CommandKind::Stop)
        .await
        .unwrap();
    let late = |s: &CodingSession| event(s, state(SessionState::Idle, RunOutcome::Succeeded));
    assert_eq!(
        ingest(&f, &session, vec![late(&session)]).await,
        Err(SessionError::Conflict)
    );
    // Only that its conversation exists is still news.
    let stopped = f.snapshot(session.id).await.session;
    assert!(!stopped.conversation_started);
    let known = event(&session, SessionEventPayload::ConversationStarted);
    ingest(&f, &session, vec![known]).await.unwrap();
    let known = f.snapshot(session.id).await.session;
    assert!(known.conversation_started);
    assert_eq!(
        (known.state, known.outcome),
        (stopped.state, stopped.outcome)
    );
    let resumed = f.run(&service, session.id, resume("Again")).await.unwrap();
    assert_eq!(
        ingest(&f, &session, vec![late(&session)]).await,
        Err(SessionError::Conflict)
    );
    assert_eq!(f.snapshot(session.id).await.session, resumed);
}

#[tokio::test]
async fn an_approval_request_needs_the_consent_the_run_started_with() {
    let f = Fixture::new().await;
    let session = f.start(&f.service(ScriptedProvider::durable())).await;
    for renew in [false, true] {
        f.repo
            .set_grant(
                f.project,
                SessionProviderKind::Simulation,
                renew,
                f.grant.root.clone(),
                0,
            )
            .await
            .unwrap();
        let (_, ask) = asked(&session, "late");
        assert_eq!(
            ingest(&f, &session, vec![ask]).await,
            Err(SessionError::ConsentRequired)
        );
    }
    // The run can still report how it ended.
    let ended = event(&session, state(SessionState::Idle, RunOutcome::Denied));
    ingest(&f, &session, vec![ended]).await.unwrap();
}

#[tokio::test]
async fn a_repeated_request_id_is_rejected_within_a_run() {
    let f = Fixture::new().await;
    let session = f.start(&f.service(ScriptedProvider::durable())).await;
    let (_, ask) = asked(&session, "permission-1");
    assert_eq!(
        ingest(&f, &session, vec![ask]).await,
        Err(SessionError::Conflict)
    );
    assert_eq!(f.repo.list_approvals().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_withdrawn_approval_cannot_be_answered_and_an_answer_cannot_be_withdrawn() {
    let f = Fixture::new().await;
    let service = f.service(ScriptedProvider::durable());
    let session = f.start(&service).await;
    let first = f.repo.list_approvals().await.unwrap().remove(0);
    ingest(&f, &session, vec![event(&session, withdrawn(first.id))])
        .await
        .unwrap();
    let after = f.snapshot(session.id).await;
    assert_eq!(after.approvals[0].state, ApprovalState::Unavailable);
    assert!(after.approvals[0].revision > first.revision);
    assert!(f.repo.list_approvals().await.unwrap().is_empty());
    assert_eq!(
        f.run(&service, session.id, reply(&first, Decision::Once))
            .await,
        Err(SessionError::Conflict)
    );

    let answered = f.start(&service).await;
    let second = f.repo.list_approvals().await.unwrap().remove(0);
    let operation = f
        .prepare(Some(answered.id), reply(&second, Decision::Once))
        .await;
    f.repo.mark_dispatching(operation.id).await.unwrap();
    let resolved = SessionEventPayload::ApprovalResolved {
        approval_id: second.id,
        decision: Decision::Once,
    };
    f.repo
        .apply(operation.id, vec![event(&answered, resolved)], now())
        .await
        .unwrap();
    assert_eq!(
        ingest(&f, &answered, vec![event(&answered, withdrawn(second.id))]).await,
        Err(SessionError::Conflict)
    );
}

#[tokio::test]
async fn a_report_waits_for_the_start_that_is_still_being_recorded() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    provider.script(|s| s.hang_dispatch = true);
    let service = f.service(provider.clone());
    let launch = service.execute(
        f.project,
        Some(f.task),
        None,
        Uuid::new_v4(),
        start("Explain"),
        now(),
    );
    let report = async {
        while provider.effects() == 0 {
            tokio::task::yield_now().await;
        }
        let session = f
            .repo
            .list_sessions(f.project, None)
            .await
            .unwrap()
            .remove(0);
        let running = event(&session, state(SessionState::Running, RunOutcome::None));
        let report = service.ingest(session.id, session.run_id, vec![running], now());
        tokio::time::timeout(std::time::Duration::from_millis(200), report).await
    };
    tokio::select! {
        _ = launch => panic!("the start should hang"),
        early = report => assert!(early.is_err(), "the report overtook the start"),
    }
}

#[tokio::test]
async fn a_start_is_announced_once_before_the_provider_answers() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let key = Uuid::new_v4();
    let calls = AtomicUsize::new(0);
    for _ in 0..2 {
        service
            .execute_observed(
                f.project,
                Some(f.task),
                None,
                key,
                start("Explain"),
                now(),
                || {
                    calls.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(provider.effects(), 0, "announced after dispatch");
                },
            )
            .await
            .unwrap();
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "a replay stores nothing new"
    );
}
