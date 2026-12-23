use devpulse_adapters::SqliteProjectRepository;
use devpulse_core::*;
use uuid::Uuid;
#[tokio::test]
async fn persists_and_deduplicates_reminders() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("p.db");
    let repo = SqliteProjectRepository::open(&db).await.unwrap();
    let p = Uuid::new_v4();
    repo.insert_project(&Project {
        id: p,
        name: "Demo".into(),
        root_path: dir.path().into(),
        trusted: false,
    })
    .await
    .unwrap();
    let t = repo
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
                reminder: Some(ReminderInput {
                    at: "2026-12-22T10:00:00Z".into(),
                    zone: "UTC".into(),
                    offset_minutes: 0,
                }),
            },
            "2026-12-22T09:00:00Z".into(),
        )
        .await
        .unwrap();
    assert_eq!(
        repo.process_due_reminders("2026-12-22T11:00:00Z".into())
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        repo.process_due_reminders("2026-12-22T11:00:00Z".into())
            .await
            .unwrap(),
        0
    );
    assert_eq!(repo.list_reminder_inbox().await.unwrap().len(), 1);
    assert_eq!(
        repo.save_project_task(
            p,
            Some(t.id),
            Some(99),
            t.input.clone(),
            "2026-12-22T11:00:00Z".into()
        )
        .await,
        Err(PlanningError::Conflict)
    );
    drop(repo);
    let reopened = SqliteProjectRepository::open(&db).await.unwrap();
    assert_eq!(reopened.get_project_plan(p).await.unwrap().tasks.len(), 1);
}
#[tokio::test]
async fn upgrades_existing_database_and_cascades_project_deletion() {
    use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
    let d = tempfile::tempdir().unwrap();
    let migrations = d.path().join("migrations");
    std::fs::create_dir(&migrations).unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for e in std::fs::read_dir(source).unwrap() {
        let e = e.unwrap();
        if e.file_name().to_string_lossy().as_ref() >= "0008" {
            continue;
        }
        std::fs::copy(e.path(), migrations.join(e.file_name())).unwrap();
    }
    let db = d.path().join("legacy.db");
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&db)
            .create_if_missing(true)
            .foreign_keys(true),
    )
    .await
    .unwrap();
    sqlx::migrate::Migrator::new(migrations.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    let p = Uuid::new_v4();
    sqlx::query("INSERT INTO projects(id,name,root_path) VALUES(?,?,?)")
        .bind(p.to_string())
        .bind("Existing")
        .bind("D:/existing")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO project_notes VALUES(?,?)")
        .bind(p.to_string())
        .bind("Keep note")
        .execute(&pool)
        .await
        .unwrap();
    let r = SqliteProjectRepository::open(&db).await.unwrap();
    assert_eq!(
        r.get_project_note(p).await.unwrap().as_deref(),
        Some("Keep note")
    );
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
                reminder: Some(ReminderInput {
                    at: "2026-12-22T10:00:00Z".into(),
                    zone: "UTC".into(),
                    offset_minutes: 0,
                }),
            },
            "2026-12-22T09:00:00Z".into(),
        )
        .await
        .unwrap();
    r.process_due_reminders("2026-12-22T11:00:00Z".into())
        .await
        .unwrap();
    sqlx::query("DELETE FROM projects WHERE id=?")
        .bind(p.to_string())
        .execute(&pool)
        .await
        .unwrap();
    for table in ["project_tasks", "task_reminders", "reminder_occurrences"] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0, "{table} for {}", t.id);
    }
}
