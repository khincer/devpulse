use std::{future::Future, sync::Mutex, task::Poll};

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use devpulse_adapters::{LocalProjectRoot, SqliteProjectRepository};
use devpulse_core::{
    CoreError, DeployProvider, DeploymentProvider, DeploymentRecord, DeploymentRepository,
    GitStatusReport, Project, ProjectService, ProviderError, VcsInspector,
};
use tokio::sync::Notify;

#[derive(Default)]
struct FixtureProvider {
    responses: Mutex<Vec<Result<Vec<DeploymentRecord>, ProviderError>>>,
    calls: Mutex<Vec<DeployProvider>>,
}

#[async_trait]
impl DeploymentProvider for FixtureProvider {
    async fn fetch(
        &self,
        _: &Project,
        provider: DeployProvider,
    ) -> Result<Vec<DeploymentRecord>, ProviderError> {
        self.calls.lock().unwrap().push(provider);
        self.responses.lock().unwrap().remove(0)
    }
}

struct NoGit;

#[async_trait]
impl VcsInspector for NoGit {
    async fn inspect(&self, _: &std::path::Path) -> Result<GitStatusReport, CoreError> {
        panic!("Deployment refresh must use its provider port")
    }
}

#[derive(Default)]
struct PausedProvider {
    entered: Notify,
    release: Notify,
}

#[async_trait]
impl DeploymentProvider for PausedProvider {
    async fn fetch(
        &self,
        _: &Project,
        provider: DeployProvider,
    ) -> Result<Vec<DeploymentRecord>, ProviderError> {
        assert_eq!(provider, DeployProvider::Gh);
        self.entered.notify_one();
        self.release.notified().await;
        Ok(vec![record(provider, "run:1", 1, "queued")])
    }
}

fn record(provider: DeployProvider, id: &str, timestamp: i64, state: &str) -> DeploymentRecord {
    DeploymentRecord {
        provider,
        external_id: id.to_owned(),
        title: format!("Deployment {id}"),
        state: state.to_owned(),
        occurred_at: Utc.timestamp_opt(timestamp, 0).unwrap(),
        environment: Some("preview".to_owned()),
        revision: Some("abc123".to_owned()),
        url: Some("https://github.com/example/project/deployments".to_owned()),
    }
}

#[tokio::test]
async fn trust_blocks_provider_calls_without_hiding_saved_history() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("history.db"))
        .await
        .unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    let id = service.register_project(temp.path()).await.unwrap().id;
    let fetcher = FixtureProvider {
        responses: Mutex::new(vec![Ok(vec![record(
            DeployProvider::Gh,
            "run:1",
            1,
            "queued",
        )])]),
        ..Default::default()
    };

    assert_eq!(
        service
            .refresh_deployments(id, &[DeployProvider::Gh], &fetcher)
            .await,
        Err(CoreError::NotTrusted)
    );
    assert!(fetcher.calls.lock().unwrap().is_empty());

    service.set_project_trust(id, true).await.unwrap();
    service
        .refresh_deployments(id, &[DeployProvider::Gh], &fetcher)
        .await
        .unwrap();
    service.set_project_trust(id, false).await.unwrap();

    assert_eq!(
        service
            .refresh_deployments(id, &[DeployProvider::Gh], &fetcher)
            .await,
        Err(CoreError::NotTrusted)
    );
    assert_eq!(*fetcher.calls.lock().unwrap(), [DeployProvider::Gh]);
    assert_eq!(service.list_deployments(id).await.unwrap().len(), 1);
}

#[tokio::test]
async fn revocation_waits_for_active_provider_and_blocks_the_next_one() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("history.db"))
        .await
        .unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    let id = service.register_project(temp.path()).await.unwrap().id;
    service.set_project_trust(id, true).await.unwrap();
    let fetcher = PausedProvider::default();

    let (result, ()) = tokio::join!(
        service.refresh_deployments(id, &[DeployProvider::Gh, DeployProvider::Aws], &fetcher),
        async {
            fetcher.entered.notified().await;
            let mut revoke = std::pin::pin!(service.set_project_trust(id, false));
            std::future::poll_fn(|context| {
                assert!(revoke.as_mut().poll(context).is_pending());
                Poll::Ready(())
            })
            .await;
            fetcher.release.notify_one();
            assert!(!revoke.await.unwrap().trusted);
        }
    );

    assert_eq!(result, Err(CoreError::NotTrusted));
    assert_eq!(service.list_deployments(id).await.unwrap().len(), 1);
}

#[tokio::test]
async fn refresh_upserts_per_provider_and_keeps_history_through_failures_and_restart() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("history.db");
    let repo = SqliteProjectRepository::open(&db).await.unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    let id = service.register_project(temp.path()).await.unwrap().id;
    service.set_project_trust(id, true).await.unwrap();
    let fetcher = FixtureProvider {
        responses: Mutex::new(vec![
            Ok(vec![record(DeployProvider::Gh, "1", 1, "queued")]),
            Ok(vec![record(DeployProvider::Vercel, "1", 3, "ready")]),
            Err(ProviderError::AuthRequired),
            Ok(vec![record(DeployProvider::Gh, "1", 2, "success")]),
            Ok(vec![record(DeployProvider::Gh, "1", 2, "unknown")]),
        ]),
        ..Default::default()
    };

    let providers = [
        DeployProvider::Gh,
        DeployProvider::Vercel,
        DeployProvider::Railway,
    ];
    let result = service
        .refresh_deployments(id, &providers, &fetcher)
        .await
        .unwrap();
    assert_eq!(result[0].imported, 1);
    assert_eq!(result[1].imported, 1);
    assert_eq!(result[2].error, Some(ProviderError::AuthRequired));
    service
        .refresh_deployments(id, &[DeployProvider::Gh, DeployProvider::Gh], &fetcher)
        .await
        .unwrap();
    service
        .refresh_deployments(id, &[DeployProvider::Gh], &fetcher)
        .await
        .unwrap();
    drop(service);

    let repo = SqliteProjectRepository::open(&db).await.unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    assert_eq!(
        service.list_deployments(id).await.unwrap(),
        [
            record(DeployProvider::Vercel, "1", 3, "ready"),
            record(DeployProvider::Gh, "1", 2, "success"),
        ]
    );
}

#[tokio::test]
async fn rejects_cross_provider_batch_without_replacing_prior_cache() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("history.db"))
        .await
        .unwrap();
    let service = ProjectService::new(repo, NoGit, LocalProjectRoot);
    let id = service.register_project(temp.path()).await.unwrap().id;
    service.set_project_trust(id, true).await.unwrap();
    let saved = record(DeployProvider::Gh, "1", 1, "queued");
    let fetcher = FixtureProvider {
        responses: Mutex::new(vec![
            Ok(vec![saved.clone()]),
            Ok(vec![
                record(DeployProvider::Gh, "1", 2, "success"),
                record(DeployProvider::Vercel, "1", 3, "failed"),
            ]),
        ]),
        ..Default::default()
    };
    service
        .refresh_deployments(id, &[DeployProvider::Gh], &fetcher)
        .await
        .unwrap();
    let outcomes = service
        .refresh_deployments(id, &[DeployProvider::Gh], &fetcher)
        .await
        .unwrap();
    assert_eq!(outcomes[0].error, Some(ProviderError::InvalidResponse));
    assert_eq!(service.list_deployments(id).await.unwrap(), [saved]);
}

#[tokio::test]
async fn repository_retains_the_latest_thousand_records_per_project() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("history.db"))
        .await
        .unwrap();
    let service = ProjectService::new(
        SqliteProjectRepository::open(&temp.path().join("history.db"))
            .await
            .unwrap(),
        NoGit,
        LocalProjectRoot,
    );
    let other = temp.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let id = service.register_project(temp.path()).await.unwrap().id;
    let other_id = service.register_project(&other).await.unwrap().id;
    repo.merge_deployments(other_id, &[record(DeployProvider::Gh, "other", 0, "ready")])
        .await
        .unwrap();
    let records = (0..=1000)
        .map(|i| record(DeployProvider::Gh, &i.to_string(), i, "ready"))
        .collect::<Vec<_>>();
    repo.merge_deployments(id, &records).await.unwrap();

    let saved = service.list_deployments(id).await.unwrap();
    assert_eq!(saved.len(), 1000);
    assert_eq!(saved.first().unwrap().external_id, "1000");
    assert_eq!(saved.last().unwrap().external_id, "1");
    assert_eq!(service.list_deployments(other_id).await.unwrap().len(), 1);
}
