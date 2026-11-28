use std::{path::Path, process::Command};

use chrono::{TimeZone, Utc};
use devpulse_adapters::{GitInspector, LocalProjectRoot, SqliteProjectRepository};
use devpulse_core::{
    CoreError, GitStatusReport, Project, ProjectRepository, ProjectService, ProjectSnapshot,
};
use uuid::Uuid;

fn git_init(root: &Path) {
    let output = Command::new("git")
        .args(["init", "--initial-branch=main", "--template="])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn snapshot_from_an_unborn_repo_survives_database_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo with spaces");
    std::fs::create_dir(&repo).unwrap();
    git_init(&repo);
    std::fs::write(repo.join("untracked file.txt"), "devpulse\n").unwrap();

    let db = tmp.path().join("data").join("devpulse.db");
    let store = SqliteProjectRepository::open(&db).await.unwrap();
    let service = ProjectService::new(store, GitInspector::discover(), LocalProjectRoot);
    let project = service.register_project(&repo).await.unwrap();
    assert_eq!(
        service.capture_snapshot(project.id).await,
        Err(CoreError::NotTrusted)
    );
    assert_eq!(
        service.register_project(&repo.join(".")).await,
        Err(CoreError::AlreadyRegistered)
    );

    service.set_project_trust(project.id, true).await.unwrap();
    let expected = service.capture_snapshot(project.id).await.unwrap();
    assert_eq!(expected.git.branch.as_deref(), Some("main"));
    assert_eq!(expected.git.head, None);
    assert_eq!(expected.git.untracked, 1);
    drop(service);

    let store = SqliteProjectRepository::open(&db).await.unwrap();
    let service = ProjectService::new(store, GitInspector::discover(), LocalProjectRoot);
    assert!(service.list_projects().await.unwrap()[0].trusted);
    assert_eq!(
        service.list_snapshots(project.id).await.unwrap(),
        vec![expected]
    );
}

#[tokio::test]
async fn a_missing_folder_never_enters_the_registry() {
    let tmp = tempfile::tempdir().unwrap();
    let store = SqliteProjectRepository::open(&tmp.path().join("devpulse.db"))
        .await
        .unwrap();
    let service = ProjectService::new(store, GitInspector::discover(), LocalProjectRoot);

    assert_eq!(
        service.register_project(&tmp.path().join("missing")).await,
        Err(CoreError::InvalidProjectFolder),
    );
    assert!(service.list_projects().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_nested_folder_never_reads_its_parent_worktree() {
    let root = tempfile::tempdir().unwrap();
    git_init(root.path());
    let nested = root.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    let store = SqliteProjectRepository::open(&root.path().join("devpulse.db"))
        .await
        .unwrap();
    let service = ProjectService::new(store, GitInspector::discover(), LocalProjectRoot);
    let project = service.register_project(&nested).await.unwrap();

    service.set_project_trust(project.id, true).await.unwrap();
    assert_eq!(
        service.capture_snapshot(project.id).await,
        Err(CoreError::NotGitRoot)
    );
    assert!(service.list_snapshots(project.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn retention_keeps_the_newest_hundred_snapshots_per_project() {
    let tmp = tempfile::tempdir().unwrap();
    let store = SqliteProjectRepository::open(&tmp.path().join("devpulse.db"))
        .await
        .unwrap();
    let first = Project {
        id: Uuid::new_v4(),
        name: "first".into(),
        root_path: tmp.path().join("first"),
        trusted: false,
    };
    let other = Project {
        id: Uuid::new_v4(),
        name: "other".into(),
        root_path: tmp.path().join("other"),
        trusted: false,
    };
    store.insert_project(&first).await.unwrap();
    store.insert_project(&other).await.unwrap();

    for timestamp in 0..101 {
        store
            .insert_snapshot(&dated_snapshot(first.id, timestamp))
            .await
            .unwrap();
    }
    let other_snapshot = dated_snapshot(other.id, 0);
    store.insert_snapshot(&other_snapshot).await.unwrap();

    let retained = store.list_snapshots(first.id).await.unwrap();
    assert_eq!(retained.len(), 100);
    assert_eq!(retained.first().unwrap().captured_at.timestamp(), 100);
    assert_eq!(retained.last().unwrap().captured_at.timestamp(), 1);
    assert_eq!(
        store.list_snapshots(other.id).await.unwrap(),
        vec![other_snapshot]
    );
}

fn dated_snapshot(project_id: Uuid, timestamp: i64) -> ProjectSnapshot {
    ProjectSnapshot {
        id: Uuid::new_v4(),
        project_id,
        captured_at: Utc.timestamp_opt(timestamp, 0).unwrap(),
        git: GitStatusReport::default(),
    }
}
