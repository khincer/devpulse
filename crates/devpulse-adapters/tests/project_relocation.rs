use std::path::{Path, PathBuf};

use chrono::Utc;
use devpulse_adapters::{GitInspector, LocalProjectRoot, SqliteProjectRepository};
use devpulse_core::{
    CoreError, GitStatusReport, ProjectRepository, ProjectService, ProjectSnapshot,
};
use uuid::Uuid;

fn folder(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::create_dir(&path).unwrap();
    path
}

#[tokio::test]
async fn relocation_preserves_id_notes_and_history() {
    let temp = tempfile::tempdir().unwrap();
    let original = folder(temp.path(), "original");
    let replacement = folder(temp.path(), "replacement");
    let db = temp.path().join("projects.db");
    let repo = SqliteProjectRepository::open(&db).await.unwrap();
    let service = ProjectService::new(repo.clone(), GitInspector::discover(), LocalProjectRoot);
    let project = service.register_project(&original).await.unwrap();
    service.set_project_trust(project.id, true).await.unwrap();
    repo.save_project_note(project.id, "Run smoke checks")
        .await
        .unwrap();
    let snapshot = ProjectSnapshot {
        id: Uuid::new_v4(),
        project_id: project.id,
        captured_at: Utc::now(),
        git: GitStatusReport::default(),
    };
    repo.insert_snapshot(&snapshot).await.unwrap();

    let moved = service
        .relocate_project(project.id, &replacement)
        .await
        .unwrap();
    drop(service);
    drop(repo);

    assert_eq!(moved.id, project.id);
    assert_eq!(moved.name, "original");
    assert_eq!(moved.root_path, replacement.canonicalize().unwrap());
    assert!(!moved.trusted);
    let reopened = SqliteProjectRepository::open(&db).await.unwrap();
    assert_eq!(reopened.project(project.id).await.unwrap(), Some(moved));
    assert_eq!(
        reopened
            .get_project_note(project.id)
            .await
            .unwrap()
            .as_deref(),
        Some("Run smoke checks")
    );
    assert_eq!(
        reopened.list_snapshots(project.id).await.unwrap(),
        vec![snapshot]
    );
}

#[tokio::test]
async fn duplicate_or_same_root_preserves_existing_trust() {
    let temp = tempfile::tempdir().unwrap();
    let original = folder(temp.path(), "original");
    let duplicate = folder(temp.path(), "duplicate");
    let repo = SqliteProjectRepository::open(&temp.path().join("projects.db"))
        .await
        .unwrap();
    let service = ProjectService::new(repo.clone(), GitInspector::discover(), LocalProjectRoot);
    let project = service.register_project(&original).await.unwrap();
    service.register_project(&duplicate).await.unwrap();
    let trusted = service.set_project_trust(project.id, true).await.unwrap();

    assert_eq!(
        service
            .relocate_project(project.id, &original.join("."))
            .await,
        Ok(trusted.clone())
    );
    assert_eq!(
        service.relocate_project(project.id, &duplicate).await,
        Err(CoreError::AlreadyRegistered)
    );
    assert_eq!(
        service
            .relocate_project(project.id, &temp.path().join("missing"))
            .await,
        Err(CoreError::InvalidProjectFolder)
    );
    assert_eq!(repo.project(project.id).await.unwrap(), Some(trusted));
}
