mod support;
use devpulse_adapters::{FakeSessionProvider, SqliteProjectRepository};
use devpulse_core::*;
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use support::*;
use uuid::Uuid;

#[tokio::test]
async fn stopping_withdraws_the_pending_approval() {
    let f = Fixture::new().await;
    let service = f.service(FakeSessionProvider::default());
    let session = f.start(&service).await;
    let pending = f.repo.list_approvals().await.unwrap().remove(0);
    f.run(&service, session.id, CommandKind::Stop)
        .await
        .unwrap();
    assert!(f.repo.list_approvals().await.unwrap().is_empty());
    assert_eq!(
        f.run(&service, session.id, reply(&pending, Decision::Once))
            .await,
        Err(SessionError::Conflict)
    );
    let after = f.snapshot(session.id).await;
    assert_eq!(after.session.outcome, RunOutcome::Cancelled);
    assert_eq!(after.approvals[0].state, ApprovalState::Unavailable);
}

#[tokio::test]
async fn stopping_a_finished_session_keeps_its_outcome() {
    let f = Fixture::new().await;
    let service = f.service(FakeSessionProvider::default());
    let session = f.start(&service).await;
    let pending = f.repo.list_approvals().await.unwrap().remove(0);
    f.run(&service, session.id, reply(&pending, Decision::Once))
        .await
        .unwrap();
    assert_eq!(
        f.run(&service, session.id, CommandKind::Stop).await,
        Err(SessionError::Conflict)
    );
    assert_eq!(
        f.snapshot(session.id).await.session.outcome,
        RunOutcome::Succeeded
    );
}

#[tokio::test]
async fn concurrent_replies_have_one_winner_and_one_effect() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    // Two services over one store: the storage claim must hold without a shared lock.
    let (a, b) = (f.service(provider.clone()), f.service(provider.clone()));
    let session = f.start(&a).await;
    let pending = f.repo.list_approvals().await.unwrap().remove(0);
    let (once, reject) = tokio::join!(
        f.run(&a, session.id, reply(&pending, Decision::Once)),
        f.run(&b, session.id, reply(&pending, Decision::Reject))
    );
    assert_ne!(once.is_ok(), reject.is_ok());
    assert_eq!(provider.effects(), 2, "one start and one reply");
    let winner = once.or(reject).unwrap();
    assert_eq!(f.snapshot(session.id).await.session.outcome, winner.outcome);
}

#[tokio::test]
async fn a_new_run_reusing_a_permission_id_does_not_revive_the_old_approval() {
    let f = Fixture::new().await;
    let service = f.service(ScriptedProvider::durable());
    let session = f.start(&service).await;
    let old = f.repo.list_approvals().await.unwrap().remove(0);
    f.run(&service, session.id, CommandKind::Stop)
        .await
        .unwrap();
    let resumed = f.run(&service, session.id, resume("Again")).await.unwrap();
    assert_ne!(resumed.run_id, session.run_id);
    let current = f.repo.list_approvals().await.unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].provider_request_id, old.provider_request_id);
    assert_ne!(current[0].id, old.id);
    assert!(
        f.run(&service, session.id, reply(&old, Decision::Once))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn invalid_provider_output_leaves_the_command_unknown() {
    let f = Fixture::new().await;
    let provider = ScriptedProvider::durable();
    provider.script(|s| {
        s.inject = Some(SessionEventPayload::RecoveryBlocked {
            code: "x".repeat(65_536),
        })
    });
    let service = f.service(provider.clone());
    let result = service
        .execute(
            f.project,
            Some(f.task),
            None,
            Uuid::new_v4(),
            start("Explain"),
            now(),
        )
        .await;
    assert_eq!(result, Err(SessionError::InvalidInput));
    let session = f
        .repo
        .list_sessions(f.project, None)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(session.state, SessionState::Unknown);
    let pending = f.repo.pending_operations().await.unwrap();
    assert_eq!(pending[0].state, CommandState::Unknown);
    let history = serde_json::to_string(&f.history(session.id).await).unwrap();
    assert!(!history.contains("xxxx"));
}

#[tokio::test]
async fn acknowledged_commands_cannot_be_applied_again() {
    let f = Fixture::new().await;
    let operation = f.prepare(None, start("Explain")).await;
    f.repo.mark_dispatching(operation.id).await.unwrap();
    f.repo.apply(operation.id, vec![], now()).await.unwrap();
    assert_eq!(
        f.repo.apply(operation.id, vec![], now()).await,
        Err(SessionError::Conflict)
    );
}

#[tokio::test]
async fn revoking_consent_voids_pending_but_keeps_resolved_history() {
    let f = Fixture::new().await;
    let service = f.service(FakeSessionProvider::default());
    let done = f.start(&service).await;
    let first = f.repo.list_approvals().await.unwrap().remove(0);
    f.run(&service, done.id, reply(&first, Decision::Once))
        .await
        .unwrap();
    let active = f.start(&service).await;

    // Trust revocation goes through the migration trigger, not a desktop handler.
    f.repo.set_trust(f.project, false).await.unwrap();
    assert_eq!(f.repo.grant(f.project).await.unwrap(), None);
    assert_eq!(
        f.snapshot(done.id).await.approvals[0].state,
        ApprovalState::Resolved
    );
    assert_eq!(
        f.snapshot(active.id).await.approvals[0].state,
        ApprovalState::Unavailable
    );
    f.repo
        .set_grant(f.project, false, f.grant.root.clone())
        .await
        .unwrap();
    assert_eq!(
        f.snapshot(done.id).await.approvals[0].state,
        ApprovalState::Resolved
    );
    let stopped = f.run(&service, active.id, CommandKind::Stop).await.unwrap();
    assert_eq!(stopped.outcome, RunOutcome::Cancelled);
}

#[tokio::test]
async fn linking_is_idempotent_and_project_scoped() {
    let f = Fixture::new().await;
    let service = f.service(FakeSessionProvider::default());
    let session = f.start(&service).await;
    f.repo
        .link_task(f.project, f.task, session.id)
        .await
        .unwrap();
    assert!(
        f.repo
            .link_task(f.project, Uuid::new_v4(), session.id)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn upgrade_from_planning_keeps_plans_and_project_deletion_removes_prompts() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("migrations");
    std::fs::create_dir(&old).unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name().to_string_lossy().as_ref() < "0009" {
            std::fs::copy(entry.path(), old.join(entry.file_name())).unwrap();
        }
    }
    let path = dir.path().join("legacy.db");
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePool::connect_with(options).await.unwrap();
    sqlx::migrate::Migrator::new(old.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    let (project, task) = (Uuid::new_v4(), Uuid::new_v4());
    let saved = ProjectTask {
        id: task,
        project_id: project,
        revision: 1,
        created_at: now(),
        updated_at: now(),
        input: TaskInput {
            title: "Kept".into(),
            details: String::new(),
            status: TaskStatus::Todo,
            due_date: None,
            milestone_id: None,
            reminder: None,
        },
    };
    sqlx::query("INSERT INTO projects(id,name,root_path,trusted) VALUES(?,'Old','D:/old',1)")
        .bind(project.to_string())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO project_tasks(id,project_id,revision,payload) VALUES(?,?,1,?)")
        .bind(task.to_string())
        .bind(project.to_string())
        .bind(serde_json::to_string(&saved).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO task_reminders VALUES(?,1,'2026-12-22T10:00:00.000Z')")
        .bind(task.to_string())
        .execute(&pool)
        .await
        .unwrap();

    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    assert_eq!(repo.get_project_plan(project).await.unwrap().tasks, [saved]);
    assert_eq!(repo.process_due_reminders(now()).await.unwrap(), 1);
    assert_eq!(repo.list_reminder_inbox().await.unwrap().len(), 1);
    assert_eq!(repo.grant(project).await.unwrap(), None);

    repo.set_grant(project, true, "D:/old".into())
        .await
        .unwrap();
    SessionService::new(repo.clone(), FakeSessionProvider::default())
        .execute(
            project,
            Some(task),
            None,
            Uuid::new_v4(),
            start("Private prompt"),
            now(),
        )
        .await
        .unwrap();
    sqlx::query("DELETE FROM projects WHERE id=?")
        .bind(project.to_string())
        .execute(&pool)
        .await
        .unwrap();
    for table in [
        "coding_sessions",
        "session_commands",
        "session_events",
        "session_approvals",
        "task_session_links",
    ] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
}
