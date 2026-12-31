use devpulse_adapters::{FakeSessionProvider, SqliteProjectRepository};
use devpulse_core::*;
use uuid::Uuid;
async fn fixture() -> (
    tempfile::TempDir,
    SqliteProjectRepository,
    Uuid,
    Uuid,
    SessionGrant,
) {
    let d = tempfile::tempdir().unwrap();
    let r = SqliteProjectRepository::open(&d.path().join("s.db"))
        .await
        .unwrap();
    let p = Uuid::new_v4();
    r.insert_project(&Project {
        id: p,
        name: "Test".into(),
        root_path: d.path().into(),
        trusted: true,
    })
    .await
    .unwrap();
    let t = r
        .save_project_task(
            p,
            None,
            None,
            TaskInput {
                title: "Task".into(),
                details: "".into(),
                status: TaskStatus::Todo,
                due_date: None,
                milestone_id: None,
                reminder: None,
            },
            "2026-12-22T12:00:00Z".into(),
        )
        .await
        .unwrap();
    let g = r
        .set_grant(
            p,
            SessionProviderKind::Simulation,
            true,
            d.path().to_string_lossy().into(),
            0,
        )
        .await
        .unwrap()
        .unwrap();
    (d, r, p, t.id, g)
}
fn now() -> String {
    "2026-12-22T12:00:00Z".into()
}
#[tokio::test]
async fn approvals_are_explicit_and_task_status_stays_independent() {
    let (_d, r, p, t, _) = fixture().await;
    let service = SessionService::new(r.clone(), FakeSessionProvider::default());
    let key = Uuid::new_v4();
    let s = service
        .execute(
            p,
            Some(t),
            None,
            key,
            CommandKind::Start {
                prompt: "Explain".into(),
            },
            now(),
        )
        .await
        .unwrap();
    assert_eq!(s.state, SessionState::AwaitingApproval);
    let same = service
        .execute(
            p,
            Some(t),
            None,
            key,
            CommandKind::Start {
                prompt: "Explain".into(),
            },
            now(),
        )
        .await
        .unwrap();
    assert_eq!(same.id, s.id);
    assert_eq!(r.list_approvals().await.unwrap().len(), 1);
    let a = r.list_approvals().await.unwrap().remove(0);
    let k = CommandKind::Reply {
        approval_id: a.id,
        expected_revision: a.revision,
        decision: Decision::Once,
    };
    let done = service
        .execute(p, None, Some(s.id), Uuid::new_v4(), k.clone(), now())
        .await
        .unwrap();
    assert_eq!(done.outcome, RunOutcome::Succeeded);
    assert_eq!(
        r.get_project_plan(p).await.unwrap().tasks[0].input.status,
        TaskStatus::Todo
    );
    assert!(
        service
            .execute(p, None, Some(s.id), Uuid::new_v4(), k, now())
            .await
            .is_err()
    );
    assert!(r.list_approvals().await.unwrap().is_empty());
}
#[tokio::test]
async fn restart_loses_nondurable_permissions_without_dispatching() {
    let (_d, r, p, t, _) = fixture().await;
    let service = SessionService::new(r.clone(), FakeSessionProvider::default());
    let s = service
        .execute(
            p,
            Some(t),
            None,
            Uuid::new_v4(),
            CommandKind::Start {
                prompt: "Explain".into(),
            },
            now(),
        )
        .await
        .unwrap();
    assert!(
        r.pending_operations(SessionProviderKind::Simulation)
            .await
            .unwrap()
            .is_empty()
    );
    let before = r.snapshot(p, s.id).await.unwrap();
    let restarted = SessionService::new(r.clone(), FakeSessionProvider::default());
    restarted.recover(now()).await.unwrap();
    let after = r.snapshot(p, s.id).await.unwrap();
    assert_eq!(after.session.state, SessionState::Interrupted);
    assert_eq!(after.approvals[0].state, ApprovalState::Unavailable);
    assert!(
        after.cursor.after_seq.parse::<u64>().unwrap()
            > before.cursor.after_seq.parse::<u64>().unwrap()
    );
    assert!(r.list_approvals().await.unwrap().is_empty());
}
#[tokio::test]
async fn consent_revoke_and_cross_project_link_fail_closed() {
    let (_d, r, p, t, g) = fixture().await;
    let o = r
        .prepare(
            p,
            SessionProviderKind::Simulation,
            None,
            Some(t),
            Uuid::new_v4(),
            g.generation,
            CommandKind::Start { prompt: "x".into() },
            now(),
        )
        .await
        .unwrap();
    r.set_grant(p, SessionProviderKind::Simulation, false, g.root.clone(), 0)
        .await
        .unwrap();
    assert_eq!(
        r.mark_dispatching(o.id).await,
        Err(SessionError::ConsentRequired)
    );
    assert!(r.link_task(Uuid::new_v4(), t, o.session_id).await.is_err());
    let next = r
        .set_grant(p, SessionProviderKind::Simulation, true, g.root, 0)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(next.generation, g.generation);
}
#[tokio::test]
async fn recovery_cancels_prepared_commands_without_launch() {
    let (_d, r, p, t, g) = fixture().await;
    let o = r
        .prepare(
            p,
            SessionProviderKind::Simulation,
            None,
            Some(t),
            Uuid::new_v4(),
            g.generation,
            CommandKind::Start { prompt: "x".into() },
            now(),
        )
        .await
        .unwrap();
    let svc = SessionService::new(r.clone(), FakeSessionProvider::default());
    svc.recover(now()).await.unwrap();
    assert!(
        r.pending_operations(SessionProviderKind::Simulation)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        r.snapshot(p, o.session_id).await.unwrap().session.state,
        SessionState::Interrupted
    );
}
#[tokio::test]
async fn pagination_rejects_reset_and_preserves_history_after_task_delete() {
    let (_d, r, p, t, _) = fixture().await;
    let svc = SessionService::new(r.clone(), FakeSessionProvider::default());
    let s = svc
        .execute(
            p,
            Some(t),
            None,
            Uuid::new_v4(),
            CommandKind::Start { prompt: "x".into() },
            now(),
        )
        .await
        .unwrap();
    let mut c = r.snapshot(p, s.id).await.unwrap().cursor;
    c.after_seq = "0".into();
    let page = r.page(p, c.clone(), 1).await.unwrap();
    assert_eq!(page.events.len(), 1);
    assert!(page.has_more);
    c.log_id = Uuid::new_v4();
    assert_eq!(r.page(p, c, 1).await, Err(SessionError::CursorReset));
    let task = &r.get_project_plan(p).await.unwrap().tasks[0];
    r.delete_project_task(p, t, task.revision).await.unwrap();
    assert!(r.list_sessions(p, Some(t)).await.unwrap().is_empty());
    assert_eq!(r.snapshot(p, s.id).await.unwrap().session.id, s.id);
}
