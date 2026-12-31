//! Slow or silent providers: every call is bounded, and Stop never waits for one.
mod support;
use devpulse_core::*;
use std::{future::Future, sync::mpsc, time::Duration};
use support::*;
use uuid::Uuid;

type Service = SessionService<devpulse_adapters::SqliteProjectRepository, ScriptedProvider>;

/// Only bounds a broken test. Slow CI disks can make honest work take many seconds.
const STUCK: Duration = Duration::from_secs(30);

/// Fails if the work waits for a hung provider call, however slow the machine is. The clock
/// stands still meanwhile, so the provider timeout cannot fire and let such work finish.
async fn promptly<T>(work: impl Future<Output = T>) -> T {
    tokio::time::pause();
    // A paused clock jumps ahead when the runtime is idle, except while a blocking task runs.
    let (release, released) = mpsc::channel::<()>();
    tokio::task::spawn_blocking(move || released.recv_timeout(STUCK));
    // Below the provider timeout, so this one fires first once the hold gives up.
    let result = tokio::time::timeout(Duration::from_secs(2), work).await;
    tokio::time::resume();
    drop(release);
    result.expect("waited for a provider call that hangs")
}

async fn until(ready: impl Fn() -> bool) {
    tokio::time::timeout(STUCK, async {
        while !ready() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the provider was never called")
}

async fn launch(f: &Fixture, service: &Service, key: Uuid) -> Result<CodingSession, SessionError> {
    service
        .execute(f.project, Some(f.task), None, key, start("Explain"), now())
        .await
}

async fn only_session(f: &Fixture) -> CodingSession {
    let mut sessions = f.repo.list_sessions(f.project, None).await.unwrap();
    assert_eq!(sessions.len(), 1);
    sessions.remove(0)
}

fn assert_cancelled(session: &CodingSession) {
    assert_eq!(session.state, SessionState::Interrupted);
    assert_eq!(session.outcome, RunOutcome::Cancelled);
}

#[tokio::test]
async fn an_unanswered_start_is_unknown_after_five_seconds_and_is_never_resent() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    provider.script(|s| (s.hang_dispatch, s.skip_wait) = (true, true));
    let service = f.service(provider.clone());
    let key = Uuid::new_v4();
    let began = tokio::time::Instant::now();
    assert_eq!(
        launch(&f, &service, key).await,
        Err(SessionError::Unavailable)
    );
    let waited = began.elapsed();
    assert!(waited >= Duration::from_secs(5) && waited < Duration::from_secs(10));
    assert_eq!(only_session(&f).await.state, SessionState::Unknown);

    assert_eq!(launch(&f, &service, key).await, Err(SessionError::Conflict));
    assert_eq!(provider.effects(), 1);
}

#[tokio::test]
async fn only_starts_and_resumes_may_take_as_long_as_their_provider_asks() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    provider.script(|s| s.launch_timeout = Some(Duration::from_secs(20)));
    let hang = |hang| provider.script(|s| (s.hang_dispatch, s.skip_wait) = (hang, hang));
    let assert_waited = |began: tokio::time::Instant, seconds| {
        let waited = began.elapsed();
        let limit = Duration::from_secs(seconds);
        assert!(waited >= limit && waited < limit + Duration::from_secs(5));
    };

    hang(true);
    let began = tokio::time::Instant::now();
    launch(&f, &service, Uuid::new_v4()).await.unwrap_err();
    assert_waited(began, 20);

    hang(false);
    let session = only_session(&f).await;
    f.run(&service, session.id, CommandKind::Stop)
        .await
        .unwrap();
    hang(true);
    let began = tokio::time::Instant::now();
    let resumed = f.run(&service, session.id, resume("Go on")).await;
    assert_eq!(resumed, Err(SessionError::Unavailable));
    assert_waited(began, 20);

    hang(false);
    let session = launch(&f, &service, Uuid::new_v4()).await.unwrap();
    let approval = f.snapshot(session.id).await.approvals.remove(0);
    hang(true);
    let began = tokio::time::Instant::now();
    let answered = f.run(&service, session.id, reply(&approval, Decision::Once));
    assert_eq!(answered.await, Err(SessionError::Unavailable));
    assert_waited(began, 5);
}

#[tokio::test]
async fn what_a_timed_out_start_did_is_applied_once() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    provider.script(|s| (s.hang_dispatch, s.skip_wait) = (true, true));
    let service = f.service(provider.clone());
    launch(&f, &service, Uuid::new_v4()).await.unwrap_err();

    service.recover(now()).await.unwrap();
    let session = only_session(&f).await;
    assert_eq!(session.state, SessionState::AwaitingApproval);
    let recovered = f.snapshot(session.id).await;
    service.recover(now()).await.unwrap();
    assert_eq!(f.snapshot(session.id).await, recovered);
    assert_eq!(provider.effects(), 1);
}

#[tokio::test]
async fn unanswered_truth_queries_leave_other_sessions_recoverable() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    provider.script(|s| s.lose_ack = true);
    launch(&f, &service, Uuid::new_v4()).await.unwrap_err();
    let silent = only_session(&f).await;
    launch(&f, &service, Uuid::new_v4()).await.unwrap_err();
    provider.script(|s| {
        s.hang_sessions = vec![silent.id];
        s.skip_wait = true;
    });

    service.recover(now()).await.unwrap();
    for session in f.repo.list_sessions(f.project, None).await.unwrap() {
        let expected = if session.id == silent.id {
            SessionState::Unknown
        } else {
            SessionState::AwaitingApproval
        };
        assert_eq!(session.state, expected);
    }
}

#[tokio::test]
async fn simultaneous_starts_with_one_key_launch_once() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let key = Uuid::new_v4();
    let (a, b) = tokio::join!(launch(&f, &service, key), launch(&f, &service, key));
    assert_eq!(a.unwrap(), b.unwrap());
    assert_eq!(provider.effects(), 1);
}

#[tokio::test]
async fn stop_does_not_wait_for_another_sessions_start() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let running = f.start(&service).await;
    provider.script(|s| s.hang_dispatch = true);
    tokio::select! {
        _ = launch(&f, &service, Uuid::new_v4()) => panic!("the start should hang"),
        stopped = async {
            until(|| provider.effects() == 2).await;
            promptly(f.run(&service, running.id, CommandKind::Stop)).await
        } => assert_cancelled(&stopped.unwrap()),
    }
}

#[tokio::test]
async fn stop_ends_a_session_whose_own_start_hangs() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    provider.script(|s| s.hang_dispatch = true);
    let service = f.service(provider.clone());
    let (started, stopped) = tokio::join!(launch(&f, &service, Uuid::new_v4()), async {
        until(|| provider.effects() == 1).await;
        let session = only_session(&f).await;
        promptly(f.run(&service, session.id, CommandKind::Stop)).await
    });
    assert_eq!(started, Err(SessionError::Unavailable));
    assert_cancelled(&stopped.unwrap());
    // The start's late result must not bring the stopped run back.
    assert_cancelled(&only_session(&f).await);
    service.recover(now()).await.unwrap();
    assert_cancelled(&only_session(&f).await);
}

#[tokio::test]
async fn a_start_stopped_before_launch_never_reaches_the_provider() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    let saved = f.prepare(None, start("Explain")).await;
    f.run(&service, saved.session_id, CommandKind::Stop)
        .await
        .unwrap();
    assert_eq!(provider.effects(), 1);

    assert_eq!(
        launch(&f, &service, saved.key).await,
        Err(SessionError::Conflict)
    );
    assert_eq!(provider.effects(), 1, "only the stop was sent");
    assert_cancelled(&only_session(&f).await);
}

#[tokio::test]
async fn recovery_holds_back_launches_but_not_stop() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let first = f.start(&f.service(provider.clone())).await;
    let second = f.start(&f.service(provider.clone())).await;
    provider.script(|s| s.hang_sessions = vec![first.id, second.id]);
    let service = SessionService::awaiting_recovery(f.repo.clone(), provider.clone());

    let (recovered, ()) = tokio::join!(service.recover(now()), async {
        let start = launch(&f, &service, Uuid::new_v4());
        assert!(
            tokio::time::timeout(Duration::from_millis(200), start)
                .await
                .is_err()
        );
        for session in [&first, &second] {
            let stopped = promptly(f.run(&service, session.id, CommandKind::Stop)).await;
            assert_cancelled(&stopped.unwrap());
        }
    });
    recovered.unwrap();
    assert_eq!(provider.effects(), 4, "two starts and two stops");
    for session in f.repo.list_sessions(f.project, None).await.unwrap() {
        assert_cancelled(&session);
    }
}

#[tokio::test]
async fn recovery_does_not_revive_a_run_stopped_before_it() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let lost = f.prepare(None, start("Explain")).await;
    f.repo.mark_dispatching(lost.id).await.unwrap();
    let session = f.snapshot(lost.session_id).await.session;
    provider.dispatch(lost, session.clone()).await.unwrap();

    let service = SessionService::awaiting_recovery(f.repo.clone(), provider.clone());
    let stopped = f.run(&service, session.id, CommandKind::Stop).await;
    assert_cancelled(&stopped.unwrap());
    service.recover(now()).await.unwrap();
    assert_cancelled(&only_session(&f).await);
    let asked = f
        .history(session.id)
        .await
        .into_iter()
        .any(|event| matches!(event.payload, SessionEventPayload::ApprovalAsked { .. }));
    assert!(!asked, "a stopped run must not ask for approval");
}

fn is_start(kind: &CommandKind) -> bool {
    matches!(kind, CommandKind::Start { .. })
}

fn is_resume(kind: &CommandKind) -> bool {
    matches!(kind, CommandKind::Resume { .. })
}

#[tokio::test]
async fn a_start_that_was_stopped_and_deleted_never_launches() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let repo = Interposed::new(&f.repo);
    let service = SessionService::new(repo.clone(), provider.clone());
    // Its session is stored, but it does not have the first turn yet.
    let (stored, go) = repo.hold_next(is_start, true);
    let key = Uuid::new_v4();
    let launch = service.execute(f.project, Some(f.task), None, key, start("Explain"), now());
    let removal = async {
        stored.notified().await;
        let session = only_session(&f).await;
        let stop = CommandKind::Stop;
        let id = Some(session.id);
        service
            .execute(f.project, None, id, Uuid::new_v4(), stop, now())
            .await
            .unwrap();
        service.delete(f.project, session.id).await.unwrap();
        provider.effects()
    };
    let removal = async {
        let effects = removal.await;
        go.notify_one();
        effects
    };
    let (launched, effects) = tokio::join!(launch, removal);
    assert_eq!(launched, Err(SessionError::Conflict));
    assert_eq!(provider.effects(), effects);
    // Nor does the deleted prompt come back.
    assert_eq!(f.repo.list_sessions(f.project, None).await.unwrap(), []);
}

#[tokio::test]
async fn deleting_a_session_waits_for_the_command_that_has_its_turn() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let repo = Interposed::new(&f.repo);
    let service = SessionService::new(repo.clone(), provider.clone());
    let started = service
        .execute(
            f.project,
            Some(f.task),
            None,
            Uuid::new_v4(),
            start("Explain"),
            now(),
        )
        .await
        .unwrap();
    let id = Some(started.id);
    let run = |kind| service.execute(f.project, None, id, Uuid::new_v4(), kind, now());
    run(CommandKind::Stop).await.unwrap();

    // The resume has the turn, while the session is still settled.
    let (reached, go) = repo.hold_next(is_resume, false);
    let deletion = async {
        reached.notified().await;
        let mut deletion = std::pin::pin!(service.delete(f.project, started.id));
        let early = tokio::time::timeout(Duration::from_millis(300), &mut deletion).await;
        assert!(early.is_err(), "did not wait: {early:?}");
        go.notify_one();
        deletion.await
    };
    let (resumed, deleted) = tokio::join!(run(resume("Go on")), deletion);
    assert_eq!(resumed.unwrap().state, SessionState::AwaitingApproval);
    assert_eq!(deleted, Err(SessionError::Conflict));

    run(CommandKind::Stop).await.unwrap();
    service.delete(f.project, started.id).await.unwrap();
    assert_eq!(f.repo.list_sessions(f.project, None).await.unwrap(), []);
}

#[tokio::test]
async fn deleting_an_active_session_is_refused_without_waiting_for_its_start() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    provider.script(|s| s.hang_dispatch = true);
    let service = f.service(provider.clone());
    let deletion = async {
        until(|| provider.effects() == 1).await;
        let session = only_session(&f).await;
        let deleted = promptly(service.delete(f.project, session.id)).await;
        assert_eq!(deleted, Err(SessionError::Conflict));
        f.run(&service, session.id, CommandKind::Stop).await
    };
    let (launched, stopped) = tokio::join!(launch(&f, &service, Uuid::new_v4()), deletion);
    launched.unwrap_err();
    assert_cancelled(&stopped.unwrap());
}
