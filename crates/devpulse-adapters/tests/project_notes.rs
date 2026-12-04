use std::path::Path;

use devpulse_adapters::SqliteProjectRepository;
use devpulse_core::{CoreError, Project, ProjectRepository};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use uuid::Uuid;

async fn create_project(repo: &SqliteProjectRepository, root: &Path, name: &str) -> Uuid {
    let id = Uuid::new_v4();
    repo.insert_project(&Project {
        id,
        name: name.to_owned(),
        root_path: root.join(name),
        trusted: false,
    })
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn notes_round_trip_as_plain_text_and_stay_with_their_project() {
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("notes.db");
    let repo = SqliteProjectRepository::open(&database).await.unwrap();
    let first = create_project(&repo, temp.path(), "first").await;
    let second = create_project(&repo, temp.path(), "second").await;
    let note = "  <b>Rollout</b>\nSecond line  ";

    assert_eq!(repo.get_project_note(first).await.unwrap(), None);
    assert_eq!(
        repo.save_project_note(first, note)
            .await
            .unwrap()
            .as_deref(),
        Some(note)
    );
    drop(repo);

    let reopened = SqliteProjectRepository::open(&database).await.unwrap();
    assert_eq!(
        reopened.get_project_note(first).await.unwrap().as_deref(),
        Some(note)
    );
    assert_eq!(reopened.get_project_note(second).await.unwrap(), None);
}

#[tokio::test]
async fn notes_limit_counts_unicode_scalars_and_preserves_an_existing_note_on_rejection() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("notes.db"))
        .await
        .unwrap();
    let id = create_project(&repo, temp.path(), "first").await;
    let allowed = "🦀".repeat(2_000);

    assert_eq!(
        repo.save_project_note(id, &allowed)
            .await
            .unwrap()
            .as_deref(),
        Some(allowed.as_str())
    );
    assert_eq!(
        repo.save_project_note(id, &"🦀".repeat(2_001)).await,
        Err(CoreError::ProjectNoteTooLong)
    );
    assert_eq!(repo.get_project_note(id).await.unwrap(), Some(allowed));
}

#[tokio::test]
async fn saving_whitespace_clears_the_note() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("notes.db"))
        .await
        .unwrap();
    let id = create_project(&repo, temp.path(), "first").await;
    repo.save_project_note(id, "Before clear").await.unwrap();

    assert_eq!(repo.save_project_note(id, " \t\n").await.unwrap(), None);
    assert_eq!(repo.get_project_note(id).await.unwrap(), None);
}

#[tokio::test]
async fn notes_reject_missing_project_ids_for_read_write_and_clear() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("notes.db"))
        .await
        .unwrap();
    let id = Uuid::new_v4();

    assert_eq!(
        repo.get_project_note(id).await,
        Err(CoreError::ProjectNotFound)
    );
    assert_eq!(
        repo.save_project_note(id, "Missing").await,
        Err(CoreError::ProjectNotFound)
    );
    assert_eq!(
        repo.save_project_note(id, "").await,
        Err(CoreError::ProjectNotFound)
    );
}

#[tokio::test]
async fn deleting_a_project_cascades_to_its_note() {
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("notes.db");
    let repo = SqliteProjectRepository::open(&database).await.unwrap();
    let id = create_project(&repo, temp.path(), "first").await;
    repo.save_project_note(id, "Remove with project")
        .await
        .unwrap();
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(database)
            .foreign_keys(true),
    )
    .await
    .unwrap();

    sqlx::query("DELETE FROM projects WHERE id = ?")
        .bind(id.to_string())
        .execute(&pool)
        .await
        .unwrap();

    let notes: i64 = sqlx::query_scalar("SELECT count(*) FROM project_notes")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(notes, 0);
}
