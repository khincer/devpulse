use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::{Arc, Weak},
};

use chrono::Utc;
use tokio::sync::{Mutex, OwnedMutexGuard};
use uuid::Uuid;

use crate::{
    CoreError, DEPLOYMENT_CACHE_LIMIT, DeployProvider, DeploymentProvider, DeploymentRecord,
    DeploymentRepository, MONITOR_BATCH_LIMIT, MonitorProbe, MonitorRecord, MonitorRepository,
    Project, ProjectRepository, ProjectRootResolver, ProjectSnapshot, ProviderError,
    ProviderOutcome, TerraformPlanner, TerraformRepository, TerraformRun, VcsInspector,
};

pub struct ProjectService<R, V, F> {
    repository: R,
    vcs: V,
    folders: F,
    trust_gate: Mutex<()>,
    project_gates: Mutex<HashMap<Uuid, Weak<Mutex<()>>>>,
}

impl<R, V, F> ProjectService<R, V, F>
where
    R: ProjectRepository + TerraformRepository,
    V: VcsInspector,
    F: ProjectRootResolver,
{
    pub async fn list_terraform_runs(&self, id: Uuid) -> Result<Vec<TerraformRun>, CoreError> {
        self.project(id).await?;
        self.repository.list_terraform_runs(id).await
    }

    pub async fn preview_terraform(
        &self,
        id: Uuid,
        approved_root: &Path,
        planner: &impl TerraformPlanner,
    ) -> Result<TerraformRun, CoreError> {
        let _project = self.lock_project(id).await;
        let project = self.project_at(id, approved_root).await?;
        if !project.trusted {
            return Err(CoreError::NotTrusted);
        }
        let started_at = Utc::now();
        let preview = planner.preview(&project).await.normalized();
        let run = TerraformRun {
            id: Uuid::new_v4(),
            outcome: preview.outcome,
            counts: preview.counts,
            started_at,
            finished_at: Utc::now().max(started_at),
        };
        self.repository.append_terraform_run(id, &run).await?;
        Ok(run)
    }
}

impl<R, V, F> ProjectService<R, V, F>
where
    R: ProjectRepository + MonitorRepository,
    V: VcsInspector,
    F: ProjectRootResolver,
{
    pub async fn list_monitor_history(&self, id: Uuid) -> Result<Vec<MonitorRecord>, CoreError> {
        self.project(id).await?;
        self.repository.list_monitor_history(id).await
    }

    pub async fn check_monitors(
        &self,
        id: Uuid,
        probe: &impl MonitorProbe,
    ) -> Result<u32, CoreError> {
        let _project = self.lock_project(id).await;
        let _gate = self.trust_gate.lock().await;
        let project = self.project(id).await?;
        if !project.trusted {
            return Err(CoreError::NotTrusted);
        }

        let records = probe.check(&project).await?;
        if records.len() > MONITOR_BATCH_LIMIT {
            return Err(CoreError::InvalidMonitorConfig);
        }
        let mut names = HashSet::new();
        if records
            .iter()
            .any(|record| !record.is_valid() || !names.insert(record.name.as_str()))
        {
            return Err(CoreError::InvalidMonitorConfig);
        }
        if !records.is_empty() {
            self.repository.append_monitor_history(id, &records).await?;
        }
        Ok(records.len() as u32)
    }
}

impl<R, V, F> ProjectService<R, V, F>
where
    R: ProjectRepository + DeploymentRepository,
    V: VcsInspector,
    F: ProjectRootResolver,
{
    pub async fn list_deployments(&self, id: Uuid) -> Result<Vec<DeploymentRecord>, CoreError> {
        self.project(id).await?;
        self.repository.list_deployments(id).await
    }

    pub async fn refresh_deployments(
        &self,
        id: Uuid,
        providers: &[DeployProvider],
        fetcher: &impl DeploymentProvider,
    ) -> Result<Vec<ProviderOutcome>, CoreError> {
        if providers.is_empty() && !self.project(id).await?.trusted {
            return Err(CoreError::NotTrusted);
        }
        let mut outcomes: Vec<ProviderOutcome> = Vec::new();
        for &provider in providers {
            if outcomes.iter().any(|outcome| outcome.provider == provider) {
                continue;
            }
            let _project = self.lock_project(id).await;
            let _gate = self.trust_gate.lock().await;
            let project = self.project(id).await?;
            if !project.trusted {
                return Err(CoreError::NotTrusted);
            }
            let result = fetcher
                .fetch(&project, provider)
                .await
                .and_then(|records| normalize_batch(provider, records));
            let (imported, error) = match result {
                Ok(records) => {
                    if !records.is_empty() {
                        self.repository.merge_deployments(id, &records).await?;
                    }
                    (records.len() as u32, None)
                }
                Err(error) => (0, Some(error)),
            };
            outcomes.push(ProviderOutcome {
                provider,
                imported,
                error,
            });
        }
        Ok(outcomes)
    }
}

fn normalize_batch(
    provider: DeployProvider,
    records: Vec<DeploymentRecord>,
) -> Result<Vec<DeploymentRecord>, ProviderError> {
    if records.len() > DEPLOYMENT_CACHE_LIMIT {
        return Err(ProviderError::InvalidResponse);
    }
    let mut unique = BTreeMap::new();
    for record in records {
        if !record.is_valid_for(provider) {
            return Err(ProviderError::InvalidResponse);
        }
        if unique
            .get(&record.external_id)
            .is_none_or(|existing: &DeploymentRecord| existing.occurred_at <= record.occurred_at)
        {
            unique.insert(record.external_id.clone(), record);
        }
    }
    Ok(unique.into_values().collect())
}

impl<R: ProjectRepository, V: VcsInspector, F: ProjectRootResolver> ProjectService<R, V, F> {
    pub fn new(repository: R, vcs: V, folders: F) -> Self {
        Self {
            repository,
            vcs,
            folders,
            trust_gate: Mutex::new(()),
            project_gates: Mutex::new(HashMap::new()),
        }
    }

    pub async fn register_project(&self, selected: &Path) -> Result<Project, CoreError> {
        let root_path = self.folders.resolve(selected).await?;
        let name = root_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(CoreError::InvalidProjectFolder)?
            .to_owned();
        let project = Project {
            id: Uuid::new_v4(),
            name,
            root_path,
            trusted: false,
        };
        self.repository.insert_project(&project).await?;
        Ok(project)
    }

    pub async fn list_projects(&self) -> Result<Vec<Project>, CoreError> {
        self.repository.list_projects().await
    }

    pub async fn relocate_project(&self, id: Uuid, selected: &Path) -> Result<Project, CoreError> {
        let _project = self.lock_project(id).await;
        let root = self.folders.resolve(selected).await?;
        let current = self.project(id).await?;
        if current.root_path == root {
            return Ok(current);
        }
        self.repository.relocate_project(id, &root).await
    }

    pub async fn remove_project(&self, id: Uuid) -> Result<(), CoreError> {
        // Waits for running project work, so it cannot save results for a removed project.
        let _project = self.lock_project(id).await;
        self.repository.remove_project(id).await
    }

    pub async fn trust_project_folder(
        &self,
        id: Uuid,
        approved_root: &Path,
    ) -> Result<Project, CoreError> {
        let _project = self.lock_project(id).await;
        let _gate = self.trust_gate.lock().await;
        self.project_at(id, approved_root).await?;
        self.repository.set_trust(id, true).await
    }

    pub async fn set_project_trust(&self, id: Uuid, trusted: bool) -> Result<Project, CoreError> {
        // A queued Terraform revocation must not hold the gate used by unrelated project tools.
        let _project = self.lock_project(id).await;
        let _gate = self.trust_gate.lock().await;
        self.repository.set_trust(id, trusted).await
    }

    async fn lock_project(&self, id: Uuid) -> OwnedMutexGuard<()> {
        let mut gates = self.project_gates.lock().await;
        gates.retain(|_, gate| gate.strong_count() > 0);
        let gate = gates.get(&id).and_then(Weak::upgrade).unwrap_or_else(|| {
            let gate = Arc::new(Mutex::new(()));
            gates.insert(id, Arc::downgrade(&gate));
            gate
        });
        drop(gates);
        gate.lock_owned().await
    }

    pub async fn capture_snapshot(&self, id: Uuid) -> Result<ProjectSnapshot, CoreError> {
        // A revoke waits for an active capture and takes effect before later captures can launch Git.
        let _project = self.lock_project(id).await;
        let _gate = self.trust_gate.lock().await;
        let project = self.project(id).await?;
        if !project.trusted {
            return Err(CoreError::NotTrusted);
        }
        let git = self.vcs.inspect(&project.root_path).await?;
        let snapshot = ProjectSnapshot {
            id: Uuid::new_v4(),
            project_id: id,
            captured_at: Utc::now(),
            git,
        };
        self.repository.insert_snapshot(&snapshot).await?;
        Ok(snapshot)
    }

    pub async fn list_snapshots(&self, id: Uuid) -> Result<Vec<ProjectSnapshot>, CoreError> {
        self.project(id).await?;
        self.repository.list_snapshots(id).await
    }

    async fn project(&self, id: Uuid) -> Result<Project, CoreError> {
        self.repository
            .project(id)
            .await?
            .ok_or(CoreError::ProjectNotFound)
    }

    async fn project_at(&self, id: Uuid, approved_root: &Path) -> Result<Project, CoreError> {
        let project = self.project(id).await?;
        if project.root_path != approved_root {
            return Err(CoreError::ProjectFolderChanged);
        }
        Ok(project)
    }
}
