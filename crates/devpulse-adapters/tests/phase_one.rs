use devpulse_adapters::{SqliteProjectRepository, inspect_project_env};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use std::fs;

#[tokio::test]
async fn dotenv_summaries_preserve_names_but_not_values_or_multiline_contents() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join(".env"),
        "\u{feff}export API_KEY='test-token'\nEMPTY=\"\"\nCOMMENT= # ignored\nSPACES=' '\nMIME=value#suffix\nMULTI=\"line one\nFALSE_KEY=not a key\nline two\"\n",
    )
    .unwrap();
    fs::write(root.path().join(".env.local"), "PORT=1234\n").unwrap();
    fs::write(root.path().join(".envrc"), "SHELL_ONLY=ignored").unwrap();
    fs::create_dir(root.path().join("nested")).unwrap();
    fs::write(root.path().join("nested/.env"), "NESTED=ignored").unwrap();

    let report = inspect_project_env(&root.path().canonicalize().unwrap())
        .await
        .unwrap();
    assert_eq!(
        report
            .files
            .iter()
            .map(|file| file.name.as_str())
            .collect::<Vec<_>>(),
        [".env", ".env.local"],
    );
    assert_eq!(
        report.files[0]
            .entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry.has_value))
            .collect::<Vec<_>>(),
        [
            ("API_KEY", true),
            ("COMMENT", false),
            ("EMPTY", false),
            ("MIME", true),
            ("MULTI", true),
            ("SPACES", true),
        ],
    );
    assert!(
        !serde_json::to_string(&report)
            .unwrap()
            .contains("test-token")
    );
    assert!(
        report
            .os_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case("PATH"))
    );
}

#[tokio::test]
async fn dotenv_scan_skips_a_file_hard_linked_from_outside_the_root() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("private");
    fs::write(&target, "OUTSIDE=should-not-read").unwrap();
    fs::hard_link(&target, root.path().join(".env")).unwrap();

    let report = inspect_project_env(&root.path().canonicalize().unwrap())
        .await
        .unwrap();
    assert!(report.files.is_empty());
}

#[tokio::test]
async fn dotenv_scan_skips_oversized_files() {
    let root = tempfile::tempdir().unwrap();
    let mut oversized = b"OUT_OF_BUDGET=1\n".to_vec();
    oversized.resize(129 * 1024, b' ');
    fs::write(root.path().join(".env"), oversized).unwrap();

    let report = inspect_project_env(&root.path().canonicalize().unwrap())
        .await
        .unwrap();
    assert!(report.files.is_empty());
}

#[tokio::test]
async fn workspace_migrations_reserve_schema_without_storing_secret_values() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("devpulse.db");
    let _repository = SqliteProjectRepository::open(&database).await.unwrap();
    let pool = SqlitePool::connect_with(SqliteConnectOptions::new().filename(database))
        .await
        .unwrap();
    let expected = [
        "agent_project_sharing",
        "coding_sessions",
        "deployments",
        "monitor_samples",
        "monitor_targets",
        "project_milestones",
        "project_monitor_history",
        "project_notes",
        "project_snapshots",
        "project_tasks",
        "projects",
        "reminder_occurrences",
        "secret_keys",
        "session_approval_details",
        "session_approvals",
        "session_commands",
        "session_events",
        "session_grants",
        "session_log_identity",
        "task_reminders",
        "task_session_links",
        "terraform_directories",
        "terraform_runs",
    ];
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND substr(name, 1, 1) != '_' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(tables, expected);
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('secret_keys') ORDER BY cid")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        columns,
        ["project_id", "key_name", "created_at", "updated_at"]
    );
}
