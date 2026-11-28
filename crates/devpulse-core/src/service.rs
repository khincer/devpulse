use std::path::Path;

use chrono::Utc;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{
    CoreError, Project, ProjectRepository, ProjectRootResolver, ProjectSnapshot, VcsInspector,
};

pub struct ProjectService<R, V, F> {
    repository: R,
    vcs: V,
    folders: F,
    trust_gate: Mutex<()>,
}

impl<R: ProjectRepository, V: VcsInspector, F: ProjectRootResolver> ProjectService<R, V, F> {
    pub fn new(repository: R, vcs: V, folders: F) -> Self {
        Self {
            repository,
            vcs,
            folders,
            trust_gate: Mutex::new(()),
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

    pub async fn set_project_trust(&self, id: Uuid, trusted: bool) -> Result<Project, CoreError> {
        let _gate = self.trust_gate.lock().await;
        self.repository.set_trust(id, trusted).await
    }

    pub async fn capture_snapshot(&self, id: Uuid) -> Result<ProjectSnapshot, CoreError> {
        // A revoke waits for an active capture and takes effect before later captures can launch Git.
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
}
