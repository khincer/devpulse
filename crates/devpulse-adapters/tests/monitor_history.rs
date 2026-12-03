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
    CoreError, GitStatusReport, MONITOR_HISTORY_LIMIT, MonitorKind, MonitorProbe, MonitorRecord,
    MonitorRepository, MonitorStatus, Project, ProjectService, VcsInspector,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};
use tokio::sync::Notify;

struct NoGit;

#[async_trait]
impl VcsInspector for NoGit {
    async fn inspect(&self, _: &Path) -> Result<GitStatusReport, CoreError> {
        panic!("Monitoring must not run Git")
    }
}

#[derive(Default)]
struct PausedProbe {
    calls: AtomicUsize,
    entered: Notify,
    release: Notify,
}

#[async_trait]
impl MonitorProbe for PausedProbe {
    async fn check(&self, project: &Project) -> Result<Vec<MonitorRecord>, CoreError> {
        assert!(project.trusted);
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.entered.notify_one();
        self.release.notified().await;
        Ok(vec![record("health", 1)])
    }
}

struct StaticProbe(Vec<MonitorRecord>);

#[async_trait]
impl MonitorProbe for StaticProbe {
    async fn check(&self, _: &Project) -> Result<Vec<MonitorRecord>, CoreError> {
        Ok(self.0.clone())
    }
}

fn record(name: &str, seconds: i64) -> MonitorRecord {
    MonitorRecord {
        name: name.to_owned(),
        kind: MonitorKind::Http,
        status: MonitorStatus::Healthy,
        checked_at: Utc.timestamp_opt(seconds, 0).unwrap(),
        http_status: Some(204),
        latency_ms: Some(18),
    }
}

#[tokio::test]
async fn revocation_waits_for_in_flight_check_and_saved_history_survives_restart() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("devpulse.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    let id = service.register_project(temp.path()).await.unwrap().id;
    let probe = PausedProbe::default();
    assert_eq!(
        service.check_monitors(id, &probe).await,
        Err(CoreError::NotTrusted)
    );
    assert_eq!(probe.calls.load(Ordering::Relaxed), 0);

    service.set_project_trust(id, true).await.unwrap();
    let (checked, ()) = tokio::join!(service.check_monitors(id, &probe), async {
        probe.entered.notified().await;
        let mut revoke = std::pin::pin!(service.set_project_trust(id, false));
        std::future::poll_fn(|context| {
            assert!(revoke.as_mut().poll(context).is_pending());
            Poll::Ready(())
        })
        .await;
        probe.release.notify_one();
        assert!(!revoke.await.unwrap().trusted);
    });
    assert_eq!(checked.unwrap(), 1);
    assert_eq!(
        service.check_monitors(id, &probe).await,
        Err(CoreError::NotTrusted)
    );
    assert_eq!(probe.calls.load(Ordering::Relaxed), 1);
    drop(service);

    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    assert_eq!(
        service.list_monitor_history(id).await.unwrap(),
        [record("health", 1)]
    );
}

#[tokio::test]
async fn rejects_the_entire_batch_when_any_record_is_invalid() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("devpulse.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    let id = service.register_project(temp.path()).await.unwrap().id;
    service.set_project_trust(id, true).await.unwrap();
    let saved = record("existing", 1);
    assert_eq!(
        service
            .check_monitors(id, &StaticProbe(vec![saved.clone()]))
            .await
            .unwrap(),
        1
    );

    let mut invalid_process = record("worker", 2);
    invalid_process.kind = MonitorKind::Process;
    for batch in [
        vec![record("health", 2), invalid_process],
        vec![record("health", 2), record("health", 3)],
        (0..9)
            .map(|index| record(&format!("check-{index}"), 2))
            .collect(),
    ] {
        assert_eq!(
            service.check_monitors(id, &StaticProbe(batch)).await,
            Err(CoreError::InvalidMonitorConfig)
        );
    }
    assert_eq!(
        service
            .check_monitors(id, &StaticProbe(Vec::new()))
            .await
            .unwrap(),
        0
    );
    assert_eq!(service.list_monitor_history(id).await.unwrap(), [saved]);
}

#[tokio::test]
async fn sqlite_retains_the_latest_five_hundred_observations_per_project() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("devpulse.db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let service = ProjectService::new(
        SqliteProjectRepository::open(&path).await.unwrap(),
        NoGit,
        LocalProjectRoot,
    );
    let id = service.register_project(temp.path()).await.unwrap().id;
    let other = temp.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let other_id = service.register_project(&other).await.unwrap().id;
    repo.append_monitor_history(other_id, &[record("other", 0)])
        .await
        .unwrap();

    let records = (0..=MONITOR_HISTORY_LIMIT as i64)
        .rev()
        .map(|seconds| record("health", seconds))
        .collect::<Vec<_>>();
    repo.append_monitor_history(id, &records).await.unwrap();
    let saved = service.list_monitor_history(id).await.unwrap();
    assert_eq!(saved.len(), MONITOR_HISTORY_LIMIT);
    assert_eq!(saved, records[..MONITOR_HISTORY_LIMIT]);
    assert_eq!(
        service.list_monitor_history(other_id).await.unwrap(),
        [record("other", 0)]
    );
}

#[tokio::test]
async fn monitor_history_distinguishes_missing_projects_from_empty_history() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("devpulse.db"))
        .await
        .unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    let project = service.register_project(temp.path()).await.unwrap();
    assert!(
        service
            .list_monitor_history(project.id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        service.list_monitor_history(uuid::Uuid::new_v4()).await,
        Err(CoreError::ProjectNotFound)
    );
}

#[tokio::test]
async fn migration_preserves_an_existing_phase_two_project() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("devpulse.db");
    let old_migrations = temp.path().join("prior-migrations");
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
    ] {
        std::fs::write(old_migrations.join(name), migration).unwrap();
    }
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::migrate::Migrator::new(old_migrations)
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    let id = uuid::Uuid::new_v4();
    sqlx::query(
        "INSERT INTO projects (id, name, root_path, trusted) VALUES (?, 'phase-two', ?, 1)",
    )
    .bind(id.to_string())
    .bind(temp.path().to_str().unwrap())
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    assert_eq!(service.list_projects().await.unwrap()[0].id, id);
    assert_eq!(
        service
            .check_monitors(id, &StaticProbe(vec![record("health", 1)]))
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        service.list_monitor_history(id).await.unwrap(),
        [record("health", 1)]
    );
}
