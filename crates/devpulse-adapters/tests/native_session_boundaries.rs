use devpulse_adapters::{FakeSessionProvider, SqliteProjectRepository};
use devpulse_core::*;
use uuid::Uuid;

const NOW: &str = "2026-12-22T12:00:00Z";

async fn fixture() -> (tempfile::TempDir, SqliteProjectRepository, Uuid, Uuid) {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&dir.path().join("sessions.db"))
        .await
        .unwrap();
    let project = Uuid::new_v4();
    repo.insert_project(&Project {
        id: project,
        name: "Fixture".into(),
        root_path: dir.path().to_owned(),
        trusted: true,
    })
    .await
    .unwrap();
    let task = repo
        .save_project_task(
            project,
            None,
            None,
            TaskInput {
                title: "Review staging".into(),
                details: String::new(),
                status: TaskStatus::Blocked,
                due_date: None,
                milestone_id: None,
                reminder: None,
            },
            NOW.into(),
        )
        .await
        .unwrap();
    (dir, repo, project, task.id)
}

async fn consent(repo: &SqliteProjectRepository, project: Uuid) {
    let root = repo
        .project(project)
        .await
        .unwrap()
        .unwrap()
        .root_path
        .to_string_lossy()
        .into_owned();
    repo.set_grant(project, SessionProviderKind::Simulation, true, root, 0)
        .await
        .unwrap();
}

#[tokio::test]
async fn trusted_folder_does_not_implicitly_authorize_sessions() {
    let (_dir, repo, project, task) = fixture().await;
    let service = SessionService::new(repo.clone(), FakeSessionProvider::default());
    assert_eq!(
        service
            .execute(
                project,
                Some(task),
                None,
                Uuid::new_v4(),
                CommandKind::Start {
                    prompt: "Inspect staging".into()
                },
                NOW.into()
            )
            .await,
        Err(SessionError::ConsentRequired)
    );
    assert!(repo.list_sessions(project, None).await.unwrap().is_empty());
}

#[tokio::test]
async fn duplicate_start_replays_but_changed_request_cannot_reuse_its_key() {
    let (_dir, repo, project, task) = fixture().await;
    consent(&repo, project).await;
    let service = SessionService::new(repo.clone(), FakeSessionProvider::default());
    let key = Uuid::new_v4();
    let kind = CommandKind::Start {
        prompt: "Inspect staging".into(),
    };
    let first = service
        .execute(project, Some(task), None, key, kind.clone(), NOW.into())
        .await
        .unwrap();
    let original = repo.snapshot(project, first.id).await.unwrap();
    let replay = service
        .execute(project, Some(task), None, key, kind, NOW.into())
        .await
        .unwrap();
    assert_eq!(first.id, replay.id);
    assert_eq!(
        repo.snapshot(project, first.id).await.unwrap().cursor,
        original.cursor
    );
    assert_eq!(
        service
            .execute(
                project,
                Some(task),
                None,
                key,
                CommandKind::Start {
                    prompt: "Different request".into()
                },
                NOW.into()
            )
            .await,
        Err(SessionError::Conflict)
    );
    assert_eq!(repo.list_sessions(project, None).await.unwrap().len(), 1);
}

#[tokio::test]
async fn approval_cannot_be_applied_to_another_session_and_does_not_complete_task() {
    let (_dir, repo, project, task) = fixture().await;
    consent(&repo, project).await;
    let service = SessionService::new(repo.clone(), FakeSessionProvider::default());
    let a = service
        .execute(
            project,
            Some(task),
            None,
            Uuid::new_v4(),
            CommandKind::Start {
                prompt: "First".into(),
            },
            NOW.into(),
        )
        .await
        .unwrap();
    let b = service
        .execute(
            project,
            Some(task),
            None,
            Uuid::new_v4(),
            CommandKind::Start {
                prompt: "Second".into(),
            },
            NOW.into(),
        )
        .await
        .unwrap();
    let request = repo
        .snapshot(project, a.id)
        .await
        .unwrap()
        .approvals
        .into_iter()
        .find(|a| a.state == ApprovalState::Pending)
        .unwrap();
    let reply = CommandKind::Reply {
        approval_id: request.id,
        expected_revision: request.revision,
        decision: Decision::Once,
    };
    assert!(
        service
            .execute(
                project,
                None,
                Some(b.id),
                Uuid::new_v4(),
                reply.clone(),
                NOW.into()
            )
            .await
            .is_err()
    );
    assert_eq!(
        repo.snapshot(project, a.id).await.unwrap().approvals[0].state,
        ApprovalState::Pending
    );
    let finished = service
        .execute(project, None, Some(a.id), Uuid::new_v4(), reply, NOW.into())
        .await
        .unwrap();
    assert_eq!(finished.outcome, RunOutcome::Succeeded);
    assert_eq!(
        repo.get_project_plan(project).await.unwrap().tasks[0]
            .input
            .status,
        TaskStatus::Blocked
    );
}

#[tokio::test]
async fn task_deletion_only_removes_link_and_preserves_private_session_history() {
    let (_dir, repo, project, task) = fixture().await;
    consent(&repo, project).await;
    let service = SessionService::new(repo.clone(), FakeSessionProvider::default());
    let session = service
        .execute(
            project,
            Some(task),
            None,
            Uuid::new_v4(),
            CommandKind::Start {
                prompt: "Review".into(),
            },
            NOW.into(),
        )
        .await
        .unwrap();
    let before = repo.snapshot(project, session.id).await.unwrap();
    repo.delete_project_task(project, task, 1).await.unwrap();
    assert_eq!(repo.snapshot(project, session.id).await.unwrap(), before);
    assert_eq!(repo.list_sessions(project, None).await.unwrap().len(), 1);
}

#[tokio::test]
async fn renewed_consent_does_not_authorize_resume_of_the_old_root_generation() {
    let (_dir, repo, project, task) = fixture().await;
    consent(&repo, project).await;
    let service = SessionService::new(repo.clone(), FakeSessionProvider::default());
    let session = service
        .execute(
            project,
            Some(task),
            None,
            Uuid::new_v4(),
            CommandKind::Start {
                prompt: "Review".into(),
            },
            NOW.into(),
        )
        .await
        .unwrap();
    let root = session.root.clone();
    repo.set_grant(
        project,
        SessionProviderKind::Simulation,
        false,
        root.clone(),
        0,
    )
    .await
    .unwrap();
    repo.set_grant(project, SessionProviderKind::Simulation, true, root, 0)
        .await
        .unwrap();
    assert!(
        service
            .execute(
                project,
                None,
                Some(session.id),
                Uuid::new_v4(),
                CommandKind::Resume {
                    prompt: "Continue".into()
                },
                NOW.into()
            )
            .await
            .is_err()
    );
    let stopped = service
        .execute(
            project,
            None,
            Some(session.id),
            Uuid::new_v4(),
            CommandKind::Stop,
            NOW.into(),
        )
        .await
        .unwrap();
    assert_eq!(stopped.outcome, RunOutcome::Cancelled);
}
