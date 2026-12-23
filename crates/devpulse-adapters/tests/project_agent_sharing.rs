use std::path::Path;

use chrono::{TimeZone, Utc};
use devpulse_adapters::{SharedAgentProject, SqliteProjectRepository};
use devpulse_core::{
    CoreError, GitStatusReport, MonitorKind, MonitorRecord, MonitorRepository, MonitorStatus,
    Project, ProjectRepository, ProjectSnapshot,
};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use uuid::Uuid;

async fn insert_project(
    repo: &SqliteProjectRepository,
    folder: &Path,
    id: Uuid,
    name: &str,
    trusted: bool,
) {
    repo.insert_project(&Project {
        id,
        name: name.to_owned(),
        root_path: folder.join(id.to_string()),
        trusted,
    })
    .await
    .unwrap();
}

async fn open_database(path: &Path) -> SqlitePool {
    SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(path)
            .foreign_keys(true),
    )
    .await
    .unwrap()
}

async fn save_observations(
    repo: &SqliteProjectRepository,
    project_id: Uuid,
    name: &str,
    second: i64,
) -> (ProjectSnapshot, MonitorRecord) {
    let at = Utc.timestamp_opt(second, 0).unwrap();
    let snapshot = ProjectSnapshot {
        id: Uuid::new_v4(),
        project_id,
        captured_at: at,
        git: GitStatusReport {
            branch: Some(name.to_owned()),
            head: None,
            upstream: None,
            divergence_known: false,
            ahead: 0,
            behind: 0,
            staged: 0,
            unstaged: 0,
            untracked: 0,
            conflicted: 0,
        },
    };
    let monitor = MonitorRecord {
        name: name.to_owned(),
        kind: MonitorKind::Process,
        status: MonitorStatus::Healthy,
        checked_at: at,
        http_status: None,
        latency_ms: None,
    };
    repo.insert_snapshot(&snapshot).await.unwrap();
    repo.append_monitor_history(project_id, std::slice::from_ref(&monitor))
        .await
        .unwrap();
    (snapshot, monitor)
}

#[tokio::test]
async fn agent_observations_start_at_opt_in_and_survive_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("projects.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let id = Uuid::new_v4();
    insert_project(&repo, temp.path(), id, "Example", true).await;
    // Deliberately later than the shared timestamp: time is not a consent boundary.
    let (private_snapshot, private_monitor) = save_observations(&repo, id, "private", 20).await;
    repo.set_project_agent_sharing(id, true).await.unwrap();
    assert_eq!(repo.get_agent_snapshot(id).await.unwrap(), None);
    assert!(
        repo.list_agent_monitor_observations(id)
            .await
            .unwrap()
            .is_empty()
    );

    let (shared_snapshot, shared_monitor) = save_observations(&repo, id, "shared", 10).await;
    repo.set_project_agent_sharing(id, true).await.unwrap();
    drop(repo);

    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    assert_eq!(
        repo.get_agent_snapshot(id).await.unwrap(),
        Some(shared_snapshot.clone())
    );
    assert_eq!(
        repo.list_agent_monitor_observations(id).await.unwrap(),
        vec![shared_monitor.clone()]
    );
    assert_eq!(
        repo.list_snapshots(id).await.unwrap(),
        vec![private_snapshot, shared_snapshot]
    );
    assert_eq!(
        repo.list_monitor_history(id).await.unwrap(),
        vec![private_monitor, shared_monitor]
    );
}

#[tokio::test]
async fn sharing_a_replacement_root_does_not_expose_prior_root_observations() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("projects.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let id = Uuid::new_v4();
    insert_project(&repo, temp.path(), id, "Example", true).await;
    repo.set_project_agent_sharing(id, true).await.unwrap();
    let (old_snapshot, old_monitor) = save_observations(&repo, id, "old-root", 20).await;
    assert!(repo.get_agent_snapshot(id).await.unwrap().is_some());
    assert_eq!(
        repo.list_agent_monitor_observations(id)
            .await
            .unwrap()
            .len(),
        1
    );

    repo.relocate_project(id, &temp.path().join("new-root"))
        .await
        .unwrap();
    assert_eq!(repo.get_agent_snapshot(id).await.unwrap(), None);
    assert!(
        repo.list_agent_monitor_observations(id)
            .await
            .unwrap()
            .is_empty()
    );
    repo.set_trust(id, true).await.unwrap();
    repo.set_project_agent_sharing(id, true).await.unwrap();
    assert_eq!(repo.get_agent_snapshot(id).await.unwrap(), None);
    assert!(
        repo.list_agent_monitor_observations(id)
            .await
            .unwrap()
            .is_empty()
    );
    let (new_snapshot, new_monitor) = save_observations(&repo, id, "new-root", 10).await;

    assert_eq!(
        repo.get_agent_snapshot(id).await.unwrap(),
        Some(new_snapshot.clone())
    );
    assert_eq!(
        repo.list_agent_monitor_observations(id).await.unwrap(),
        vec![new_monitor.clone()]
    );
    assert_eq!(
        repo.list_snapshots(id).await.unwrap(),
        vec![old_snapshot, new_snapshot]
    );
    assert_eq!(
        repo.list_monitor_history(id).await.unwrap(),
        vec![old_monitor, new_monitor]
    );
}

#[tokio::test]
async fn agent_monitors_are_limited_to_the_eight_newest_observations() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("projects.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let id = Uuid::new_v4();
    insert_project(&repo, temp.path(), id, "Example", true).await;
    repo.set_project_agent_sharing(id, true).await.unwrap();
    for second in [0, 2, 3, 9, 4, 5, 6, 7, 8, 1] {
        save_observations(&repo, id, "same monitor", second).await;
    }

    let seconds = repo
        .list_agent_monitor_observations(id)
        .await
        .unwrap()
        .into_iter()
        .map(|record| record.checked_at.timestamp())
        .collect::<Vec<_>>();
    assert_eq!(seconds, vec![9, 8, 7, 6, 5, 4, 3, 2]);
    let snapshot = repo.get_agent_snapshot(id).await.unwrap().unwrap();
    assert_eq!(snapshot.captured_at.timestamp(), 9);
}

#[tokio::test]
async fn a_new_opt_in_never_reuses_a_revoked_generation() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("projects.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let id = Uuid::new_v4();
    insert_project(&repo, temp.path(), id, "Example", true).await;
    let db = open_database(&path).await;
    let generation = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT generation FROM agent_project_sharing WHERE project_id = ?",
        )
        .bind(id.to_string())
        .fetch_one(&db)
        .await
        .unwrap()
    };

    repo.set_project_agent_sharing(id, true).await.unwrap();
    let first = generation().await;
    repo.set_project_agent_sharing(id, true).await.unwrap();
    assert_eq!(generation().await, first);

    repo.set_project_agent_sharing(id, false).await.unwrap();
    repo.set_project_agent_sharing(id, true).await.unwrap();
    assert_ne!(generation().await, first);
}

#[tokio::test]
async fn trusted_projects_are_private_until_explicitly_shared() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("projects.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let id = Uuid::new_v4();
    insert_project(&repo, temp.path(), id, "Example", true).await;

    assert_eq!(repo.get_project_agent_sharing(id).await, Ok(false));
    assert_eq!(
        repo.get_project_agent_sharing(Uuid::new_v4()).await,
        Ok(false)
    );
    assert!(
        repo.list_shared_agent_projects(None, 50)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(repo.set_project_agent_sharing(id, true).await, Ok(true));
    assert_eq!(repo.set_project_agent_sharing(id, true).await, Ok(true));
    drop(repo);

    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    assert_eq!(repo.get_project_agent_sharing(id).await, Ok(true));
    assert_eq!(
        repo.list_shared_agent_projects(None, 50).await.unwrap(),
        vec![SharedAgentProject {
            project_id: id,
            display_name: "Example".to_owned(),
        }]
    );
    assert_eq!(repo.set_project_agent_sharing(id, false).await, Ok(false));
    assert_eq!(repo.set_project_agent_sharing(id, false).await, Ok(false));
    assert_eq!(repo.get_project_agent_sharing(id).await, Ok(false));
    assert!(
        repo.list_shared_agent_projects(None, 50)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn opting_in_requires_current_trust() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("projects.db"))
        .await
        .unwrap();
    let id = Uuid::new_v4();
    let missing_id = Uuid::new_v4();
    insert_project(&repo, temp.path(), id, "Untrusted", false).await;

    assert_eq!(
        repo.set_project_agent_sharing(id, true).await,
        Err(CoreError::NotTrusted)
    );
    assert_eq!(repo.set_project_agent_sharing(id, false).await, Ok(false));
    assert_eq!(
        repo.set_project_agent_sharing(missing_id, true).await,
        Err(CoreError::ProjectNotFound)
    );
    assert_eq!(
        repo.set_project_agent_sharing(missing_id, false).await,
        Err(CoreError::ProjectNotFound)
    );
    repo.set_trust(id, true).await.unwrap();
    assert_eq!(repo.get_project_agent_sharing(id).await, Ok(false));
}

#[tokio::test]
async fn reads_require_current_trust_even_if_a_share_row_exists() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("projects.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let id = Uuid::new_v4();
    insert_project(&repo, temp.path(), id, "Untrusted", false).await;

    let db = open_database(&path).await;
    let generation = Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO agent_project_sharing (project_id, generation) VALUES (?, ?)")
        .bind(id.to_string())
        .bind(&generation)
        .execute(&db)
        .await
        .unwrap();
    save_observations(&repo, id, "private", 20).await;
    // Simulate stale provenance matching a stale grant to exercise fail-closed reads.
    sqlx::query("UPDATE project_snapshots SET agent_sharing_generation = ? WHERE project_id = ?")
        .bind(&generation)
        .bind(id.to_string())
        .execute(&db)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE project_monitor_history SET agent_sharing_generation = ? WHERE project_id = ?",
    )
    .bind(&generation)
    .bind(id.to_string())
    .execute(&db)
    .await
    .unwrap();

    assert_eq!(repo.get_project_agent_sharing(id).await, Ok(false));
    assert_eq!(repo.get_agent_snapshot(id).await.unwrap(), None);
    assert!(
        repo.list_agent_monitor_observations(id)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        repo.list_shared_agent_projects(None, 50)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn regaining_trust_after_revocation_does_not_restore_sharing_on_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("projects.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let id = Uuid::new_v4();
    insert_project(&repo, temp.path(), id, "Example", true).await;
    repo.set_project_agent_sharing(id, true).await.unwrap();

    repo.set_trust(id, false).await.unwrap();
    assert_eq!(repo.get_project_agent_sharing(id).await, Ok(false));
    drop(repo);

    let reopened = SqliteProjectRepository::open(&path).await.unwrap();
    reopened.set_trust(id, true).await.unwrap();
    assert_eq!(reopened.get_project_agent_sharing(id).await, Ok(false));
    assert!(
        reopened
            .list_shared_agent_projects(None, 50)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn regaining_trust_after_relocation_does_not_restore_sharing_on_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("projects.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let id = Uuid::new_v4();
    insert_project(&repo, temp.path(), id, "Example", true).await;
    repo.set_project_agent_sharing(id, true).await.unwrap();

    let moved = repo
        .relocate_project(id, &temp.path().join("new-root"))
        .await
        .unwrap();
    assert!(!moved.trusted);
    drop(repo);

    let reopened = SqliteProjectRepository::open(&path).await.unwrap();
    reopened.set_trust(id, true).await.unwrap();
    assert_eq!(reopened.get_project_agent_sharing(id).await, Ok(false));
}

#[tokio::test]
async fn a_root_change_clears_sharing_even_without_a_trust_change() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("projects.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let id = Uuid::new_v4();
    insert_project(&repo, temp.path(), id, "Example", true).await;
    repo.set_project_agent_sharing(id, true).await.unwrap();

    let db = open_database(&path).await;
    sqlx::query("UPDATE projects SET root_path = ? WHERE id = ?")
        .bind(temp.path().join("new-root").to_str().unwrap())
        .bind(id.to_string())
        .execute(&db)
        .await
        .unwrap();
    assert!(repo.project(id).await.unwrap().unwrap().trusted);
    assert_eq!(repo.get_project_agent_sharing(id).await, Ok(false));
}

#[tokio::test]
async fn unchanged_or_rejected_updates_do_not_remove_sharing() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("projects.db"))
        .await
        .unwrap();
    let id = Uuid::new_v4();
    let other = Uuid::new_v4();
    insert_project(&repo, temp.path(), id, "Example", true).await;
    insert_project(&repo, temp.path(), other, "Other", true).await;
    repo.set_project_agent_sharing(id, true).await.unwrap();

    repo.set_trust(id, true).await.unwrap();
    repo.relocate_project(id, &temp.path().join(id.to_string()))
        .await
        .unwrap();
    assert_eq!(
        repo.relocate_project(id, &temp.path().join(other.to_string()))
            .await,
        Err(CoreError::AlreadyRegistered)
    );
    assert_eq!(repo.get_project_agent_sharing(id).await, Ok(true));
}

#[tokio::test]
async fn shared_projects_page_in_uuid_order_with_an_exclusive_cursor() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("projects.db"))
        .await
        .unwrap();

    // Reverse insertion order and identical names make UUID the only valid sort key.
    let ids = (0..53).map(Uuid::from_u128).collect::<Vec<_>>();
    for &id in ids.iter().rev() {
        insert_project(&repo, temp.path(), id, "Example", true).await;
        if id != ids[1] {
            repo.set_project_agent_sharing(id, true).await.unwrap();
        }
    }

    let page = repo.list_shared_agent_projects(None, 51).await.unwrap();
    let page_ids: Vec<_> = page.iter().map(|entry| entry.project_id).collect();
    assert_eq!(page_ids, [&ids[..1], &ids[2..52]].concat());
    assert_eq!(
        repo.list_shared_agent_projects(None, u32::MAX)
            .await
            .unwrap(),
        page
    );
    let tail = repo
        .list_shared_agent_projects(Some(page[49].project_id), 50)
        .await
        .unwrap();
    let tail_ids: Vec<_> = tail.into_iter().map(|entry| entry.project_id).collect();
    assert_eq!(tail_ids, ids[51..]);
    assert!(
        repo.list_shared_agent_projects(Some(ids[52]), 50)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        repo.list_shared_agent_projects(None, 0)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn deleting_a_project_cannot_leave_sharing_for_a_future_registration() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("projects.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let id = Uuid::new_v4();
    insert_project(&repo, temp.path(), id, "Example", true).await;

    repo.set_project_agent_sharing(id, true).await.unwrap();
    let db = open_database(&path).await;
    sqlx::query("DELETE FROM projects WHERE id = ?")
        .bind(id.to_string())
        .execute(&db)
        .await
        .unwrap();
    insert_project(&repo, temp.path(), id, "Registered again", true).await;

    let still_shared: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM agent_project_sharing WHERE project_id = ?)",
    )
    .bind(id.to_string())
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(!still_shared);
}
