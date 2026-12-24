#[allow(dead_code)] // The simulated approval tests cover the rest.
#[path = "../src/session_runtime.rs"]
mod session_runtime;
#[path = "../../crates/devpulse-adapters/tests/support/mod.rs"]
mod support;

use devpulse_core::*;
use support::*;

#[test]
fn quit_requires_stopping_active_sessions() {
    use SessionState::*;
    for active in [Starting, Running, AwaitingApproval, Unknown] {
        assert!(!session_runtime::can_quit([Idle, active]));
    }
    assert!(session_runtime::can_quit([Idle, Interrupted, Failed]));
    assert!(session_runtime::can_quit([]));
}

#[tokio::test]
async fn revoked_consent_stops_every_active_session_and_then_allows_quit() {
    let f = Fixture::new().await;
    let service = f.service(ScriptedProvider::durable());
    f.start(&service).await;
    f.start(&service).await;
    f.repo.set_trust(f.project, false).await.unwrap();
    session_runtime::stop_active(&service, f.project)
        .await
        .unwrap();
    let sessions = f.repo.list_sessions(f.project, None).await.unwrap();
    assert!(sessions.iter().all(|s| s.outcome == RunOutcome::Cancelled));
    assert!(session_runtime::can_quit(
        sessions.into_iter().map(|s| s.state)
    ));
}

#[tokio::test]
async fn revoked_consent_does_not_wait_for_a_start_that_hangs() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    provider.script(|s| s.hang_dispatch = true);
    let service = f.service(provider.clone());
    let launch = service.execute(
        f.project,
        Some(f.task),
        None,
        uuid::Uuid::new_v4(),
        start("Explain"),
        now(),
    );
    let revoke = async {
        while provider.effects() == 0 {
            tokio::task::yield_now().await;
        }
        f.repo.set_trust(f.project, false).await.unwrap();
        let stop = session_runtime::stop_active(&service, f.project);
        tokio::time::timeout(std::time::Duration::from_secs(2), stop).await
    };
    let (launched, revoked) = tokio::join!(launch, revoke);
    assert_eq!(revoked.expect("stop waited for the start"), Ok(()));
    assert!(launched.is_err());
    let sessions = f.repo.list_sessions(f.project, None).await.unwrap();
    assert_eq!(sessions[0].outcome, RunOutcome::Cancelled);
}

#[tokio::test]
async fn an_unconfirmed_stop_is_reported_and_blocks_quit() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    let service = f.service(provider.clone());
    f.start(&service).await;
    f.start(&service).await;
    provider.script(|s| s.fail_before = true);
    assert_eq!(
        session_runtime::stop_active(&service, f.project).await,
        Err(SessionError::Unavailable)
    );
    let sessions = f.repo.list_sessions(f.project, None).await.unwrap();
    assert!(sessions.iter().all(|s| s.state == SessionState::Unknown));
    assert!(!session_runtime::can_quit(
        sessions.into_iter().map(|s| s.state)
    ));

    // A later explicit stop still works.
    provider.script(|s| s.fail_before = false);
    session_runtime::stop_active(&service, f.project)
        .await
        .unwrap();
}

#[tokio::test]
async fn moving_the_folder_ends_consent_for_existing_sessions() {
    let f = Fixture::new().await;
    let service = f.service(ScriptedProvider::durable());
    let session = f.start(&service).await;
    let pending = f.repo.list_approvals().await.unwrap().remove(0);
    let moved = tempfile::tempdir().unwrap();
    f.repo
        .relocate_project(f.project, moved.path())
        .await
        .unwrap();
    assert_eq!(
        f.repo
            .grant(f.project, SessionProviderKind::Simulation)
            .await
            .unwrap(),
        None
    );
    assert!(
        f.run(&service, session.id, reply(&pending, Decision::Once))
            .await
            .is_err()
    );
    session_runtime::stop_active(&service, f.project)
        .await
        .unwrap();
    // History keeps the folder the session actually ran against.
    assert_eq!(f.snapshot(session.id).await.session.root, f.grant.root);
}
