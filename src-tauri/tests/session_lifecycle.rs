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

#[tokio::test(start_paused = true)]
async fn changes_reach_the_window_at_most_four_times_a_second_and_never_get_lost() {
    use std::{cell::RefCell, time::Duration};
    use tokio::time::{Instant, sleep};
    use uuid::Uuid;

    let shown = RefCell::new(vec![]);
    let last_sent = RefCell::new(std::collections::HashMap::new());
    let (sender, changes) = tokio::sync::mpsc::unbounded_channel();
    let projects = [Uuid::new_v4(), Uuid::new_v4()];
    let started = Instant::now();
    let show = |project: Uuid| shown.borrow_mut().push((Instant::now(), project));
    let forward = session_runtime::forward_changes(changes, show);
    let change = async {
        // Bursts and pauses of different lengths, and a second project that is hardly busy.
        for (count, pause, rest) in [
            (1, 0, 90),
            (300, 5, 700),
            (3, 120, 10),
            (1, 0, 4000),
            (9, 1, 0),
        ] {
            for _ in 0..count {
                sender.send(projects[0]).unwrap();
                last_sent.borrow_mut().insert(projects[0], Instant::now());
                sleep(Duration::from_millis(pause)).await;
            }
            sender.send(projects[1]).unwrap();
            last_sent.borrow_mut().insert(projects[1], Instant::now());
            sleep(Duration::from_millis(rest)).await;
        }
        drop(sender);
    };
    tokio::join!(forward, change);

    let shown = shown.into_inner();
    assert_eq!(shown[0], (started, projects[0]), "the first is not delayed");
    for project in projects {
        let times: Vec<_> = shown
            .iter()
            .filter_map(|(at, of)| (*of == project).then_some(*at))
            .collect();
        for at in &times {
            let second = *at..*at + Duration::from_secs(1);
            let count = times.iter().filter(|at| second.contains(at)).count();
            assert!(count <= 4, "{count} in one second");
        }
        assert!(*times.last().unwrap() >= last_sent.borrow()[&project]);
    }
    let busy = shown.iter().filter(|(_, of)| *of == projects[0]).count();
    assert!(busy >= 8, "a busy project is still followed: {busy}");
}

#[tokio::test(start_paused = true)]
async fn drafts_reach_the_window_at_most_ten_times_a_second_and_end_with_the_latest() {
    use std::{sync::Mutex, time::Duration};
    use tokio::time::{Instant, sleep};
    use uuid::Uuid;

    let shown = Mutex::new(vec![]);
    let (sender, drafts) = tokio::sync::mpsc::channel(16);
    let sessions = [Uuid::new_v4(), Uuid::new_v4()];
    let show = |draft: (Uuid, u32)| shown.lock().unwrap().push((Instant::now(), draft));
    let forward = session_runtime::forward_drafts(drafts, |draft| draft.0, show);
    let write = async {
        // Twice, with a pause that must not allow a burst.
        for round in 0..2 {
            for number in 0..300 {
                for session in sessions {
                    sender.send((session, round * 1000 + number)).await.unwrap();
                }
                sleep(Duration::from_millis(5)).await;
            }
            sleep(Duration::from_secs(3)).await;
        }
        drop(sender);
    };
    tokio::join!(forward, write);

    let shown = shown.into_inner().unwrap();
    for (at, _) in &shown {
        let second = *at..*at + Duration::from_secs(1);
        let count = shown.iter().filter(|(at, _)| second.contains(at)).count();
        assert!(count <= 10, "{count} in one second");
    }
    for session in sessions {
        let numbers: Vec<u32> = shown
            .iter()
            .filter(|(_, draft)| draft.0 == session)
            .map(|(_, draft)| draft.1)
            .collect();
        assert!(numbers.is_sorted());
        assert!(numbers.contains(&299) && numbers.last() == Some(&1299));
        assert!(numbers.len() > 10);
    }
}
