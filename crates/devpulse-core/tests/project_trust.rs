use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use devpulse_core::{
    CoreError, GitStatusReport, Project, ProjectRepository, ProjectRootResolver, ProjectService,
    ProjectSnapshot, VcsInspector,
};
use uuid::Uuid;

#[derive(Default)]
struct Store {
    projects: Mutex<HashMap<Uuid, Project>>,
    snapshots: Mutex<Vec<ProjectSnapshot>>,
}

#[async_trait]
impl ProjectRepository for Store {
    async fn insert_project(&self, project: &Project) -> Result<(), CoreError> {
        self.projects
            .lock()
            .unwrap()
            .insert(project.id, project.clone());
        Ok(())
    }

    async fn project(&self, id: Uuid) -> Result<Option<Project>, CoreError> {
        Ok(self.projects.lock().unwrap().get(&id).cloned())
    }

    async fn list_projects(&self) -> Result<Vec<Project>, CoreError> {
        Ok(self.projects.lock().unwrap().values().cloned().collect())
    }

    async fn set_trust(&self, id: Uuid, trusted: bool) -> Result<Project, CoreError> {
        let mut projects = self.projects.lock().unwrap();
        let project = projects.get_mut(&id).ok_or(CoreError::ProjectNotFound)?;
        project.trusted = trusted;
        Ok(project.clone())
    }

    async fn insert_snapshot(&self, snapshot: &ProjectSnapshot) -> Result<(), CoreError> {
        self.snapshots.lock().unwrap().push(snapshot.clone());
        Ok(())
    }

    async fn list_snapshots(&self, id: Uuid) -> Result<Vec<ProjectSnapshot>, CoreError> {
        Ok(self
            .snapshots
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.project_id == id)
            .cloned()
            .collect())
    }
}

struct Root;

#[async_trait]
impl ProjectRootResolver for Root {
    async fn resolve(&self, _: &Path) -> Result<PathBuf, CoreError> {
        Ok(std::env::temp_dir().join("devpulse-project"))
    }
}

#[derive(Default)]
struct Inspector(AtomicUsize);

#[async_trait]
impl VcsInspector for &Inspector {
    async fn inspect(&self, _: &Path) -> Result<GitStatusReport, CoreError> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(GitStatusReport {
            branch: Some("main".into()),
            ..GitStatusReport::default()
        })
    }
}

#[tokio::test]
async fn registering_and_revoking_a_project_deny_git_inspection() {
    let git = Inspector::default();
    let service = ProjectService::new(Store::default(), &git, Root);
    let project = service
        .register_project(Path::new("registered folder"))
        .await
        .unwrap();

    assert!(!project.trusted);
    assert_eq!(project.name, "devpulse-project");
    assert_eq!(
        service.capture_snapshot(project.id).await,
        Err(CoreError::NotTrusted)
    );
    assert_eq!(git.0.load(Ordering::Relaxed), 0);

    assert!(
        service
            .set_project_trust(project.id, true)
            .await
            .unwrap()
            .trusted
    );
    let snapshot = service.capture_snapshot(project.id).await.unwrap();
    assert_eq!(snapshot.git.branch.as_deref(), Some("main"));

    assert!(
        !service
            .set_project_trust(project.id, false)
            .await
            .unwrap()
            .trusted
    );
    assert_eq!(
        service.capture_snapshot(project.id).await,
        Err(CoreError::NotTrusted)
    );
    assert_eq!(git.0.load(Ordering::Relaxed), 1);
    assert_eq!(
        service.list_snapshots(project.id).await.unwrap(),
        vec![snapshot]
    );
}
