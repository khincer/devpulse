use std::{
    future::Future,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    task::Poll,
};

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use devpulse_adapters::{LocalProjectRoot, SqliteProjectRepository};
use devpulse_core::{
    CoreError, GitStatusReport, MonitorKind, MonitorProbe, MonitorRecord, MonitorStatus, Project,
    ProjectService, TERRAFORM_HISTORY_LIMIT, TerraformCounts, TerraformOutcome, TerraformPlanner,
    TerraformPreview, TerraformRepository, TerraformRun, VcsInspector,
};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use tokio::sync::Notify;
use uuid::Uuid;

struct NoGit;

#[async_trait]
impl VcsInspector for NoGit {
    async fn inspect(&self, _: &Path) -> Result<GitStatusReport, CoreError> {
        panic!("Preview must not run a Git inspection")
    }
}

struct UnexpectedProbe;

#[async_trait]
impl MonitorProbe for UnexpectedProbe {
    async fn check(&self, _: &Project) -> Result<Vec<MonitorRecord>, CoreError> {
        panic!("A later tool must wait for the queued revocation")
    }
}

#[derive(Default)]
struct PausedPlanner {
    calls: AtomicUsize,
    entered: Notify,
    release: Notify,
}

#[async_trait]
impl TerraformPlanner for PausedPlanner {
    async fn preview(&self, project: &Project, _: &Path) -> TerraformPreview {
        assert!(project.trusted);
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.entered.notify_one();
        self.release.notified().await;
        TerraformPreview {
            outcome: TerraformOutcome::Changes,
            counts: Some(TerraformCounts {
                add: 3,
                change: 2,
                remove: 1,
                import: 1,
            }),
        }
    }
}

struct StaticPlanner(TerraformOutcome, Option<TerraformCounts>);

#[async_trait]
impl TerraformPlanner for StaticPlanner {
    async fn preview(&self, _: &Project, _: &Path) -> TerraformPreview {
        TerraformPreview {
            outcome: self.0,
            counts: self.1,
        }
    }
}

const ZERO_COUNTS: TerraformCounts = TerraformCounts {
    add: 0,
    change: 0,
    remove: 0,
    import: 0,
};

#[tokio::test]
async fn same_project_revocation_queues_before_another_preview_and_history_survives_restart() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("devpulse.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    let project = service.register_project(temp.path()).await.unwrap();
    std::fs::write(temp.path().join("main.tf"), "").unwrap();
    let id = project.id;
    let planner = PausedPlanner::default();
    assert_eq!(
        service
            .preview_terraform(id, &project.root_path, "", &planner)
            .await,
        Err(CoreError::NotTrusted)
    );
    assert_eq!(planner.calls.load(Ordering::Relaxed), 0);

    service.set_project_trust(id, true).await.unwrap();
    let (run, ()) = tokio::join!(
        service.preview_terraform(id, &project.root_path, "", &planner),
        async {
            planner.entered.notified().await;
            let mut revoke = std::pin::pin!(service.set_project_trust(id, false));
            let should_not_run = StaticPlanner(TerraformOutcome::Failed, None);
            let mut waiting_preview = std::pin::pin!(service.preview_terraform(
                id,
                &project.root_path,
                "",
                &should_not_run
            ));
            let mut waiting_monitor = std::pin::pin!(service.check_monitors(id, &UnexpectedProbe));
            std::future::poll_fn(|context| {
                assert!(revoke.as_mut().poll(context).is_pending());
                assert!(waiting_preview.as_mut().poll(context).is_pending());
                Poll::Ready(())
            })
            .await;
            assert!(
                tokio::time::timeout(
                    std::time::Duration::from_millis(100),
                    waiting_monitor.as_mut(),
                )
                .await
                .is_err()
            );
            planner.release.notify_one();
            assert!(!revoke.await.unwrap().trusted);
            assert_eq!(waiting_preview.await, Err(CoreError::NotTrusted));
            assert_eq!(waiting_monitor.await, Err(CoreError::NotTrusted));
        }
    );
    let run = run.unwrap();
    assert_eq!(run.outcome, TerraformOutcome::Changes);
    assert_eq!(run.counts.unwrap().add, 3);
    assert!(run.finished_at >= run.started_at);
    assert_eq!(planner.calls.load(Ordering::Relaxed), 1);
    drop(service);

    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    assert!(!service.list_projects().await.unwrap()[0].trusted);
    assert_eq!(service.list_terraform_runs(id).await.unwrap(), [run]);
}

#[tokio::test]
async fn preview_does_not_hold_other_projects_trust_gate() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("devpulse.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    let project = service.register_project(temp.path()).await.unwrap();
    std::fs::write(temp.path().join("main.tf"), "").unwrap();
    let id = project.id;
    let other = temp.path().join("another-project");
    std::fs::create_dir(&other).unwrap();
    let other_id = service.register_project(&other).await.unwrap().id;
    service.set_project_trust(id, true).await.unwrap();
    service.set_project_trust(other_id, true).await.unwrap();
    let planner = PausedPlanner::default();

    let (run, revoked) = tokio::join!(
        service.preview_terraform(id, &project.root_path, "", &planner),
        async {
            planner.entered.notified().await;
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                service.set_project_trust(other_id, false),
            )
            .await;
            planner.release.notify_one();
            result.unwrap().unwrap()
        }
    );
    assert_eq!(run.unwrap().outcome, TerraformOutcome::Changes);
    assert!(!revoked.trusted);
}

#[tokio::test]
async fn preview_records_sanitized_failures_and_allows_output_only_changes() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("devpulse.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    let project = service.register_project(temp.path()).await.unwrap();
    std::fs::write(temp.path().join("main.tf"), "").unwrap();
    let id = project.id;
    service.set_project_trust(id, true).await.unwrap();
    let mut expected = Vec::new();
    for (outcome, counts, expected_outcome, expected_counts) in [
        (
            TerraformOutcome::Changes,
            Some(ZERO_COUNTS),
            TerraformOutcome::Changes,
            Some(ZERO_COUNTS),
        ),
        (
            TerraformOutcome::NoChanges,
            Some(ZERO_COUNTS),
            TerraformOutcome::NoChanges,
            Some(ZERO_COUNTS),
        ),
        (
            TerraformOutcome::NoChanges,
            Some(TerraformCounts {
                add: 1,
                ..ZERO_COUNTS
            }),
            TerraformOutcome::InvalidOutput,
            None,
        ),
        (
            TerraformOutcome::Failed,
            Some(ZERO_COUNTS),
            TerraformOutcome::InvalidOutput,
            None,
        ),
        (
            TerraformOutcome::TimedOut,
            None,
            TerraformOutcome::TimedOut,
            None,
        ),
        (
            TerraformOutcome::CliUnavailable,
            None,
            TerraformOutcome::CliUnavailable,
            None,
        ),
        (
            TerraformOutcome::UnsupportedBackend,
            None,
            TerraformOutcome::UnsupportedBackend,
            None,
        ),
    ] {
        let run = service
            .preview_terraform(id, &project.root_path, "", &StaticPlanner(outcome, counts))
            .await
            .unwrap();
        assert_eq!(
            (run.outcome, run.counts),
            (expected_outcome, expected_counts)
        );
        expected.push(run);
    }
    expected.reverse();
    assert_eq!(service.list_terraform_runs(id).await.unwrap(), expected);
    assert_eq!(
        service.list_terraform_runs(Uuid::new_v4()).await,
        Err(CoreError::ProjectNotFound)
    );
    let pool = SqlitePool::connect_with(SqliteConnectOptions::new().filename(path))
        .await
        .unwrap();
    let metadata: Vec<(String, String)> = sqlx::query_as(
        "SELECT DISTINCT action, workspace FROM terraform_runs WHERE project_id = ?",
    )
    .bind(id.to_string())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(metadata, [("plan".to_owned(), String::new())]);
}

#[tokio::test]
async fn terraform_history_keeps_the_latest_hundred_per_project() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("devpulse.db"))
        .await
        .unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    let first = service.register_project(temp.path()).await.unwrap().id;
    let other = temp.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let second = service.register_project(&other).await.unwrap().id;
    let other_run = run(0);
    let direct_repository = SqliteProjectRepository::open(&temp.path().join("devpulse.db"))
        .await
        .unwrap();
    direct_repository
        .append_terraform_run(second, &other_run)
        .await
        .unwrap();

    let mut entries = Vec::new();
    for seconds in 0..=TERRAFORM_HISTORY_LIMIT as i64 {
        let run = run(seconds);
        direct_repository
            .append_terraform_run(first, &run)
            .await
            .unwrap();
        entries.push(run);
    }
    entries.reverse();
    assert_eq!(
        service.list_terraform_runs(first).await.unwrap(),
        entries[..TERRAFORM_HISTORY_LIMIT]
    );
    assert_eq!(
        service.list_terraform_runs(second).await.unwrap(),
        [other_run]
    );
}

fn run(seconds: i64) -> TerraformRun {
    TerraformRun {
        id: Uuid::new_v4(),
        outcome: TerraformOutcome::Failed,
        counts: None,
        working_directory: Some("live".into()),
        started_at: Utc.timestamp_opt(seconds, 0).unwrap(),
        finished_at: Utc.timestamp_opt(seconds, 0).unwrap(),
    }
}

#[tokio::test]
async fn phase_three_database_and_legacy_terraform_metadata_survive_additive_migration() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("devpulse.db");
    let root = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::write(root.join("main.tf"), "").unwrap();
    let old_migrations = temp.path().join("phase-three");
    std::fs::create_dir(&old_migrations).unwrap();
    for (name, migration) in [
        (
            "0001_init.sql",
            include_bytes!("../migrations/0001_init.sql").as_slice(),
        ),
        (
            "0002_foundation_metadata.sql",
            include_bytes!("../migrations/0002_foundation_metadata.sql").as_slice(),
        ),
        (
            "0003_deployment_details.sql",
            include_bytes!("../migrations/0003_deployment_details.sql").as_slice(),
        ),
        (
            "0004_monitor_history.sql",
            include_bytes!("../migrations/0004_monitor_history.sql").as_slice(),
        ),
    ] {
        std::fs::write(old_migrations.join(name), migration).unwrap();
    }
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let pool = SqlitePool::connect_with(options.clone()).await.unwrap();
    sqlx::migrate::Migrator::new(old_migrations)
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    let project = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO projects (id, name, root_path, trusted) VALUES (?, 'phase-three', ?, 1)",
    )
    .bind(project.to_string())
    .bind(root.to_str().unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let legacy = Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO terraform_runs (id, project_id, workspace, action, state, started_at) VALUES (?, ?, 'legacy-workspace', 'apply', 'legacy-state', '2026-01-01T00:00:00Z')")
        .bind(&legacy)
        .bind(project.to_string())
        .execute(&pool)
        .await
        .unwrap();
    let monitor = MonitorRecord {
        name: "existing check".into(),
        kind: MonitorKind::Http,
        status: MonitorStatus::Healthy,
        checked_at: Utc.timestamp_opt(1, 0).unwrap(),
        http_status: Some(204),
        latency_ms: Some(15),
    };
    sqlx::query(
        "INSERT INTO project_monitor_history (project_id, checked_at, record_json) VALUES (?, ?, ?)",
    )
    .bind(project.to_string())
    .bind(monitor.checked_at.to_rfc3339())
    .bind(serde_json::to_string(&monitor).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    assert!(
        service
            .list_terraform_runs(project)
            .await
            .unwrap()
            .is_empty()
    );
    let new = service
        .preview_terraform(
            project,
            &root,
            "",
            &StaticPlanner(TerraformOutcome::Failed, None),
        )
        .await
        .unwrap();
    assert_eq!(service.list_terraform_runs(project).await.unwrap(), [new]);
    assert_eq!(
        service.list_monitor_history(project).await.unwrap(),
        [monitor]
    );
    let pool = SqlitePool::connect_with(options).await.unwrap();
    let preserved: (String, String, String, Option<String>) = sqlx::query_as(
        "SELECT workspace, action, state, finished_at FROM terraform_runs WHERE id = ?",
    )
    .bind(legacy)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        preserved,
        (
            "legacy-workspace".into(),
            "apply".into(),
            "legacy-state".into(),
            None
        )
    );
}

#[tokio::test]
async fn previews_saved_before_directory_selection_do_not_gain_a_directory() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("devpulse.db");
    let service = ProjectService::new(
        SqliteProjectRepository::open(&path).await.unwrap(),
        NoGit,
        LocalProjectRoot,
    );
    let id = service.register_project(temp.path()).await.unwrap().id;
    let pool = SqlitePool::connect_with(SqliteConnectOptions::new().filename(path))
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO terraform_runs (id, project_id, workspace, action, state, started_at, finished_at, preview_metadata)
         VALUES (?, ?, '', 'plan', 'failed', '2026-12-01T00:00:00Z', '2026-12-01T00:00:01Z', 1)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(id.to_string())
    .execute(&pool)
    .await
    .unwrap();
    let runs = service.list_terraform_runs(id).await.unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].working_directory, None);
}
