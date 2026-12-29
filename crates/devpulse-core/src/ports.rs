use std::path::{Path, PathBuf};

use async_trait::async_trait;
use uuid::Uuid;

use crate::{CoreError, GitStatusReport, Project, ProjectSnapshot};

#[async_trait]
pub trait ProjectRepository: Send + Sync {
    async fn insert_project(&self, project: &Project) -> Result<(), CoreError>;
    async fn project(&self, id: Uuid) -> Result<Option<Project>, CoreError>;
    async fn list_projects(&self) -> Result<Vec<Project>, CoreError>;
    async fn relocate_project(&self, id: Uuid, root: &Path) -> Result<Project, CoreError>;
    /// Deletes the project with everything stored for it, never its folder. Fails with
    /// `ProjectSessionsActive` while any of its sessions is unsettled.
    async fn remove_project(&self, id: Uuid) -> Result<(), CoreError>;
    async fn set_trust(&self, id: Uuid, trusted: bool) -> Result<Project, CoreError>;
    async fn insert_snapshot(&self, snapshot: &ProjectSnapshot) -> Result<(), CoreError>;
    async fn list_snapshots(&self, id: Uuid) -> Result<Vec<ProjectSnapshot>, CoreError>;
}

#[async_trait]
pub trait ProjectRootResolver: Send + Sync {
    async fn resolve(&self, selected: &Path) -> Result<PathBuf, CoreError>;
}

#[async_trait]
pub trait TerraformDirectoryResolver: Send + Sync {
    /// Returns the folder for a project-relative directory after checking that it is inside
    /// the project, is not reached through a link, and holds Terraform configuration now.
    /// Fails with `TerraformDirectoryUnavailable` otherwise, or with
    /// `TerraformDirectoryTooLong` if Windows could not run a process there.
    async fn resolve_directory(&self, root: &Path, directory: &str) -> Result<PathBuf, CoreError>;
}

#[async_trait]
pub trait VcsInspector: Send + Sync {
    async fn inspect(&self, root: &Path) -> Result<GitStatusReport, CoreError>;
}
