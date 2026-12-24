mod support;
use devpulse_adapters::FakeSessionProvider;
use devpulse_core::*;
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use support::*;
use uuid::Uuid;

#[tokio::test]
async fn interrupted_old_run_never_alters_a_resumed_run() {
    let f = Fixture::new().await;
    let lost = f.prepare(None, start("Explain")).await;
    f.repo.mark_dispatching(lost.id).await.unwrap();

    // Process restart: the non-durable provider remembers nothing.
    let restarted = f.service(FakeSessionProvider::default());
    restarted.recover(now()).await.unwrap();
    let session = f.snapshot(lost.session_id).await.session;
    assert_eq!(session.state, SessionState::Interrupted);
    assert!(f.repo.pending_operations().await.unwrap().is_empty());

    let resumed = f
        .run(&restarted, session.id, resume("Continue"))
        .await
        .unwrap();
    assert_eq!(resumed.state, SessionState::AwaitingApproval);
    restarted.recover(now()).await.unwrap();
    let after = f.snapshot(session.id).await;
    assert_eq!(after.session.state, SessionState::AwaitingApproval);
    assert_eq!(after.session.run_id, resumed.run_id);
    assert_eq!(f.repo.list_approvals().await.unwrap().len(), 1);
}

#[tokio::test]
async fn lost_start_acknowledgment_is_recovered_without_a_second_launch() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    provider.script(|s| s.lose_ack = true);
    let service = f.service(provider.clone());
    let key = Uuid::new_v4();
    let attempt =
        |key| service.execute(f.project, Some(f.task), None, key, start("Explain"), now());
    assert_eq!(attempt(key).await, Err(SessionError::Unavailable));
    let id = f.repo.list_sessions(f.project, None).await.unwrap()[0].id;
    assert_eq!(f.snapshot(id).await.session.state, SessionState::Unknown);
    // The outcome is unknown, so the same key must not launch again.
    assert_eq!(attempt(key).await, Err(SessionError::Conflict));

    f.service(provider.clone()).recover(now()).await.unwrap();
    let recovered = f.snapshot(id).await;
    assert_eq!(recovered.session.state, SessionState::AwaitingApproval);
    assert_eq!(f.repo.list_approvals().await.unwrap().len(), 1);
    assert_eq!(provider.effects(), 1);

    // Recovering again learns nothing new, so it records nothing new.
    f.service(provider.clone()).recover(now()).await.unwrap();
    assert_eq!(f.snapshot(id).await, recovered);
}

#[tokio::test]
async fn lost_reply_acknowledgment_applies_the_providers_result_once() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let session = f.start(&service).await;
    let pending = f.repo.list_approvals().await.unwrap().remove(0);
    provider.script(|s| s.lose_ack = true);
    assert!(
        f.run(&service, session.id, reply(&pending, Decision::Once))
            .await
            .is_err()
    );
    f.service(provider.clone()).recover(now()).await.unwrap();
    let after = f.snapshot(session.id).await;
    assert_eq!(after.session.state, SessionState::Idle);
    assert_eq!(after.session.outcome, RunOutcome::Succeeded);
    assert_eq!(after.approvals[0].state, ApprovalState::Resolved);
    assert_eq!(provider.effects(), 2);
}

#[tokio::test]
async fn undelivered_reply_needs_a_fresh_decision_on_a_durable_provider() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let session = f.start(&service).await;
    let first = f.repo.list_approvals().await.unwrap().remove(0);
    provider.script(|s| s.fail_before = true);
    assert!(
        f.run(&service, session.id, reply(&first, Decision::Once))
            .await
            .is_err()
    );
    assert!(f.repo.list_approvals().await.unwrap().is_empty());

    provider.script(|s| s.fail_before = false);
    let restarted = f.service(provider.clone());
    restarted.recover(now()).await.unwrap();
    assert!(
        f.repo
            .pending_operations()
            .await
            .unwrap()
            .iter()
            .all(|o| o.state != CommandState::Unknown)
    );
    assert_eq!(provider.effects(), 1, "recovery must not send the reply");
    let fresh = f.repo.list_approvals().await.unwrap().remove(0);
    assert_eq!(fresh.id, first.id);
    assert_eq!(
        f.run(&restarted, session.id, reply(&first, Decision::Once))
            .await,
        Err(SessionError::Conflict)
    );
    let done = f
        .run(&restarted, session.id, reply(&fresh, Decision::Reject))
        .await
        .unwrap();
    assert_eq!(done.outcome, RunOutcome::Denied);
}

#[tokio::test]
async fn unsent_stop_or_reply_does_not_invent_a_cancelled_run() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let session = f.start(&service).await;
    let pending = f.repo.list_approvals().await.unwrap().remove(0);
    for kind in [CommandKind::Stop, reply(&pending, Decision::Once)] {
        f.prepare(Some(session.id), kind).await;
        f.service(provider.clone()).recover(now()).await.unwrap();
        let after = f.snapshot(session.id).await;
        assert_eq!(after.session.state, SessionState::AwaitingApproval);
        assert_eq!(after.session.outcome, RunOutcome::None);
        let listed = f.repo.list_approvals().await.unwrap();
        assert_eq!(listed, std::slice::from_ref(&pending));
    }
    assert_eq!(provider.effects(), 1);
}

#[tokio::test]
async fn failed_truth_query_is_unknown_until_the_provider_answers() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let session = f.start(&service).await;
    let pending = f.repo.list_approvals().await.unwrap().remove(0);
    provider.script(|s| s.fail_sessions = vec![session.id]);
    service.recover(now()).await.unwrap();
    let after = f.snapshot(session.id).await.session;
    assert_eq!(after.state, SessionState::Unknown);
    assert_eq!(after.outcome, RunOutcome::Unknown);
    assert!(f.repo.list_approvals().await.unwrap().is_empty());
    assert_eq!(
        f.run(&service, session.id, reply(&pending, Decision::Once))
            .await,
        Err(SessionError::Conflict)
    );

    provider.script(|s| s.fail_sessions.clear());
    service.recover(now()).await.unwrap();
    assert_eq!(
        f.snapshot(session.id).await.session.state,
        SessionState::AwaitingApproval
    );
    assert_eq!(f.repo.list_approvals().await.unwrap(), [pending]);
    assert_eq!(provider.effects(), 1);
}

#[tokio::test]
async fn one_corrupt_session_does_not_block_recovery_of_the_others() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let broken = f.start(&service).await;
    let healthy = f.start(&service).await;
    provider.script(|s| s.corrupt_sessions = vec![broken.id]);
    service.recover(now()).await.unwrap();
    assert_eq!(
        f.snapshot(broken.id).await.session.state,
        SessionState::Unknown
    );
    assert_eq!(
        f.snapshot(healthy.id).await.session.state,
        SessionState::AwaitingApproval
    );
}

#[tokio::test]
async fn permission_resolved_elsewhere_is_adopted() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let session = f.start(&service).await;
    let pending = f.repo.list_approvals().await.unwrap().remove(0);
    provider.resolve_elsewhere(&session, pending.id);
    service.recover(now()).await.unwrap();
    let after = f.snapshot(session.id).await;
    assert_eq!(after.session.state, SessionState::Idle);
    assert_eq!(after.approvals[0].state, ApprovalState::Resolved);
    assert!(f.repo.list_approvals().await.unwrap().is_empty());
}

#[tokio::test]
async fn everything_but_stop_is_refused_until_recovery_succeeds() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let session = f.start(&f.service(provider.clone())).await;
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new().filename(f.dir.path().join("sessions.db")),
    )
    .await
    .unwrap();
    sqlx::query("ALTER TABLE session_commands RENAME TO hidden_commands")
        .execute(&pool)
        .await
        .unwrap();

    let service = SessionService::awaiting_recovery(f.repo.clone(), provider.clone());
    assert_eq!(service.recover(now()).await, Err(SessionError::Storage));
    assert_eq!(
        service.ensure_recovered(now()).await,
        Err(SessionError::Recovering)
    );
    assert_eq!(
        f.run(&service, session.id, resume("Again")).await,
        Err(SessionError::Recovering)
    );
    // Stop is attempted, and reports the storage failure itself.
    assert_eq!(
        f.run(&service, session.id, CommandKind::Stop).await,
        Err(SessionError::Storage)
    );
    // Saved activity stays readable while controls are blocked.
    assert_eq!(f.snapshot(session.id).await.session.id, session.id);

    sqlx::query("ALTER TABLE hidden_commands RENAME TO session_commands")
        .execute(&pool)
        .await
        .unwrap();
    service.ensure_recovered(now()).await.unwrap();
    let stopped = f
        .run(&service, session.id, CommandKind::Stop)
        .await
        .unwrap();
    assert_eq!(stopped.outcome, RunOutcome::Cancelled);
}

#[tokio::test]
async fn replayed_history_matches_the_snapshot() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let session = f.start(&service).await;
    f.run(&service, session.id, CommandKind::Stop)
        .await
        .unwrap();
    f.run(&service, session.id, resume("Again")).await.unwrap();
    service.recover(now()).await.unwrap();

    let snapshot = f.snapshot(session.id).await;
    let events = f.history(session.id).await;
    assert_eq!(events[0].payload, SessionEventPayload::SessionCreated);
    let (mut state, mut outcome) = (SessionState::Starting, RunOutcome::None);
    for event in &events {
        match &event.payload {
            SessionEventPayload::StateChanged {
                state: s,
                outcome: o,
            } => (state, outcome) = (s.clone(), o.clone()),
            SessionEventPayload::ApprovalAsked { .. } => state = SessionState::AwaitingApproval,
            _ => {}
        }
    }
    assert_eq!(state, snapshot.session.state);
    assert_eq!(outcome, snapshot.session.outcome);
    assert_eq!(events.last().unwrap().run_id, snapshot.session.run_id);
    assert_eq!(events.len() as i32 + 1, snapshot.session.revision);
}

/// Leaves a reply that the provider never received, and returns the approval it answered.
async fn undelivered_reply(f: &Fixture, provider: &ScriptedProvider) -> SessionApproval {
    let service = f.service(provider.clone());
    let session = f.start(&service).await;
    let pending = f.repo.list_approvals().await.unwrap().remove(0);
    provider.script(|s| s.fail_before = true);
    let answered = f
        .run(&service, session.id, reply(&pending, Decision::Once))
        .await;
    assert_eq!(answered, Err(SessionError::Unavailable));
    provider.script(|s| s.fail_before = false);
    pending
}

#[tokio::test]
async fn an_approval_whose_answer_is_uncertain_is_no_longer_pending() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let approval = undelivered_reply(&f, &provider).await;
    let after = f.snapshot(approval.session_id).await;
    assert_eq!(after.session.state, SessionState::Unknown);
    assert_eq!(after.approvals[0].state, ApprovalState::Unavailable);
}

#[tokio::test]
async fn an_undelivered_reply_does_not_reopen_an_approval_that_lost_its_consent() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let approval = undelivered_reply(&f, &provider).await;
    f.repo.set_trust(f.project, false).await.unwrap();
    f.service(provider.clone()).recover(now()).await.unwrap();
    let after = f.snapshot(approval.session_id).await;
    assert_eq!(after.approvals[0].state, ApprovalState::Unavailable);
}

#[tokio::test]
async fn an_undelivered_reply_does_not_reopen_a_withdrawn_approval() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let approval = undelivered_reply(&f, &provider).await;
    let session = f.snapshot(approval.session_id).await.session;
    let withdrawn = SessionEventPayload::ApprovalWithdrawn {
        approval_id: approval.id,
        reason: WithdrawnReason::Expired,
    };
    f.repo
        .ingest(
            session.id,
            session.run_id,
            vec![event(&session, withdrawn)],
            now(),
        )
        .await
        .unwrap();
    f.service(provider.clone()).recover(now()).await.unwrap();
    let after = f.snapshot(session.id).await;
    assert_eq!(after.approvals[0].state, ApprovalState::Unavailable);
}

#[tokio::test]
async fn an_unconfirmed_stop_can_be_followed_by_a_new_one() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let session = f.start(&service).await;
    let key = Uuid::new_v4();
    let stop = |key| {
        service.execute(
            f.project,
            None,
            Some(session.id),
            key,
            CommandKind::Stop,
            now(),
        )
    };
    provider.script(|s| s.fail_before = true);
    assert_eq!(stop(key).await, Err(SessionError::Unavailable));
    provider.script(|s| s.fail_before = false);
    assert_eq!(stop(key).await, Err(SessionError::Conflict));
    let stopped = stop(Uuid::new_v4()).await.unwrap();
    assert_eq!(stopped.outcome, RunOutcome::Cancelled);
}

#[tokio::test]
async fn a_report_survives_a_short_storage_failure() {
    let f = Fixture::new().await;
    let service = f.service(ScriptedProvider::default());
    let session = f.start(&service).await;
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new().filename(f.dir.path().join("sessions.db")),
    )
    .await
    .unwrap();
    let rename = async |from: &str, to: &str| {
        let sql = format!("ALTER TABLE {from} RENAME TO {to}");
        sqlx::query(&sql).execute(&pool).await.unwrap();
    };
    let ended = event(
        &session,
        SessionEventPayload::StateChanged {
            state: SessionState::Idle,
            outcome: RunOutcome::Succeeded,
        },
    );
    let report = || service.ingest(session.id, session.run_id, vec![ended.clone()], now());

    rename("session_events", "hidden_events").await;
    // A lasting failure is reported instead of retried forever.
    assert_eq!(report().await, Err(SessionError::Storage));
    let repair = async {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        rename("hidden_events", "session_events").await;
    };
    let (recorded, ()) = tokio::join!(report(), repair);
    recorded.unwrap();
    let after = f.snapshot(session.id).await.session;
    assert_eq!(after.outcome, RunOutcome::Succeeded);
}
