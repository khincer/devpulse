mod support;

use devpulse_adapters::{
    FakeSessionProvider, GitInspector, LocalProjectRoot, SqliteProjectRepository,
};
use devpulse_core::*;
use support::{Fixture, now, start};
use uuid::Uuid;

type Service = ProjectService<SqliteProjectRepository, GitInspector, LocalProjectRoot>;

fn projects(f: &Fixture) -> Service {
    ProjectService::new(f.repo.clone(), GitInspector::discover(), LocalProjectRoot)
}

async fn start_session(
    f: &Fixture,
    sessions: &SessionService<SqliteProjectRepository, FakeSessionProvider>,
) -> CodingSession {
    let kind = start("Private prompt");
    sessions
        .execute(f.project, Some(f.task), None, Uuid::new_v4(), kind, now())
        .await
        .unwrap()
}

#[tokio::test]
async fn removal_deletes_only_that_projects_data_and_never_its_folder() {
    let f = Fixture::new().await;
    let kept_dir = tempfile::tempdir().unwrap();
    let source = f.dir.path().join("source.txt");
    std::fs::write(&source, "keep me").unwrap();
    let kept = projects(&f)
        .register_project(kept_dir.path())
        .await
        .unwrap();
    f.repo
        .save_project_note(f.project, "Private note")
        .await
        .unwrap();

    projects(&f).remove_project(f.project).await.unwrap();

    assert_eq!(projects(&f).list_projects().await.unwrap(), [kept]);
    assert_eq!(std::fs::read_to_string(source).unwrap(), "keep me");
    assert_eq!(
        projects(&f).remove_project(f.project).await,
        Err(CoreError::ProjectNotFound)
    );
}

#[tokio::test]
async fn a_project_whose_folder_is_gone_can_be_removed() {
    let f = Fixture::new().await;
    let missing = tempfile::tempdir().unwrap();
    let project = projects(&f).register_project(missing.path()).await.unwrap();
    missing.close().unwrap();

    projects(&f).remove_project(project.id).await.unwrap();

    assert_eq!(f.repo.project(project.id).await.unwrap(), None);
}

#[tokio::test]
async fn an_active_session_blocks_removal_until_it_is_stopped() {
    let f = Fixture::new().await;
    let sessions = f.service(FakeSessionProvider::default());
    let session = start_session(&f, &sessions).await;
    assert!(!session.state.is_settled());

    assert_eq!(
        projects(&f).remove_project(f.project).await,
        Err(CoreError::ProjectSessionsActive)
    );
    assert!(f.repo.project(f.project).await.unwrap().is_some());

    let id = Some(session.id);
    sessions
        .execute(
            f.project,
            None,
            id,
            Uuid::new_v4(),
            CommandKind::Stop,
            now(),
        )
        .await
        .unwrap();
    projects(&f).remove_project(f.project).await.unwrap();
    assert_eq!(f.repo.project(f.project).await.unwrap(), None);
}
