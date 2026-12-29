use std::{
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::Poll,
};

use async_trait::async_trait;
use devpulse_core::{
    CoreError, GitStatusReport, Project, ProjectRepository, ProjectRootResolver, ProjectService,
    ProjectSnapshot, TerraformDirectoryResolver, TerraformOutcome, TerraformPlanner,
    TerraformPreview, TerraformRepository, TerraformRun, VcsInspector,
};
use tokio::sync::Notify;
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

    async fn relocate_project(&self, id: Uuid, root: &Path) -> Result<Project, CoreError> {
        let mut projects = self.projects.lock().unwrap();
        let project = projects.get_mut(&id).ok_or(CoreError::ProjectNotFound)?;
        project.root_path = root.to_path_buf();
        project.trusted = false;
        Ok(project.clone())
    }

    async fn remove_project(&self, id: Uuid) -> Result<(), CoreError> {
        self.projects
            .lock()
            .unwrap()
            .remove(&id)
            .map(|_| ())
            .ok_or(CoreError::ProjectNotFound)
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

#[async_trait]
impl TerraformRepository for Store {
    async fn list_terraform_runs(&self, _: Uuid) -> Result<Vec<TerraformRun>, CoreError> {
        unreachable!("This test does not read Terraform history")
    }

    async fn append_terraform_run(&self, _: Uuid, _: &TerraformRun) -> Result<(), CoreError> {
        Ok(())
    }

    async fn terraform_directory(&self, _: Uuid) -> Result<Option<String>, CoreError> {
        Ok(None)
    }

    async fn save_terraform_directory(&self, _: Uuid, _: &str) -> Result<(), CoreError> {
        unreachable!("This test does not choose a Terraform directory")
    }
}

#[derive(Default)]
struct PausedPlanner {
    entered: Notify,
    release: Notify,
}

struct UnexpectedPlanner;

#[async_trait]
impl TerraformPlanner for UnexpectedPlanner {
    async fn preview(&self, _: &Project, _: &Path) -> TerraformPreview {
        panic!("A stale folder approval must not start Terraform")
    }
}

#[async_trait]
impl TerraformPlanner for PausedPlanner {
    async fn preview(&self, _: &Project, _: &Path) -> TerraformPreview {
        self.entered.notify_one();
        self.release.notified().await;
        TerraformPreview {
            outcome: TerraformOutcome::Failed,
            counts: None,
        }
    }
}

struct Root;

#[async_trait]
impl ProjectRootResolver for Root {
    async fn resolve(&self, selected: &Path) -> Result<PathBuf, CoreError> {
        let name = if selected == Path::new("replacement") {
            "replacement"
        } else {
            "devpulse-project"
        };
        Ok(std::env::temp_dir().join(name))
    }
}

#[async_trait]
impl TerraformDirectoryResolver for Root {
    async fn resolve_directory(&self, root: &Path, _: &str) -> Result<PathBuf, CoreError> {
        Ok(root.to_owned())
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

#[tokio::test]
async fn a_revocation_queued_behind_a_preview_still_precedes_later_git_launches() {
    let git = Inspector::default();
    let service = ProjectService::new(Store::default(), &git, Root);
    let project = service
        .register_project(Path::new("project"))
        .await
        .unwrap();
    service.set_project_trust(project.id, true).await.unwrap();
    let planner = PausedPlanner::default();

    let (run, ()) = tokio::join!(
        service.preview_terraform(project.id, &project.root_path, "", &planner),
        async {
            planner.entered.notified().await;
            let mut revoke = std::pin::pin!(service.set_project_trust(project.id, false));
            let mut capture = std::pin::pin!(service.capture_snapshot(project.id));
            std::future::poll_fn(|context| {
                assert!(revoke.as_mut().poll(context).is_pending());
                assert!(capture.as_mut().poll(context).is_pending());
                Poll::Ready(())
            })
            .await;
            planner.release.notify_one();
            assert!(!revoke.await.unwrap().trusted);
            assert_eq!(capture.await, Err(CoreError::NotTrusted));
        }
    );
    assert!(run.is_ok());
    assert_eq!(git.0.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn approval_for_an_old_root_never_trusts_a_new_root() {
    let git = Inspector::default();
    let service = ProjectService::new(Store::default(), &git, Root);
    let original = service
        .register_project(Path::new("original"))
        .await
        .unwrap();
    let moved = service
        .relocate_project(original.id, Path::new("replacement"))
        .await
        .unwrap();

    assert_ne!(original.root_path, moved.root_path);
    assert_eq!(
        service
            .trust_project_folder(original.id, &original.root_path)
            .await,
        Err(CoreError::ProjectFolderChanged),
    );
    assert!(!service.list_projects().await.unwrap()[0].trusted);
    assert!(
        service
            .trust_project_folder(original.id, &moved.root_path)
            .await
            .unwrap()
            .trusted
    );
}

#[tokio::test]
async fn preview_approval_for_an_old_root_never_launches_on_a_retrusted_root() {
    let git = Inspector::default();
    let service = ProjectService::new(Store::default(), &git, Root);
    let original = service
        .register_project(Path::new("original"))
        .await
        .unwrap();
    service
        .trust_project_folder(original.id, &original.root_path)
        .await
        .unwrap();
    let moved = service
        .relocate_project(original.id, Path::new("replacement"))
        .await
        .unwrap();
    service
        .trust_project_folder(moved.id, &moved.root_path)
        .await
        .unwrap();

    assert_eq!(
        service
            .preview_terraform(original.id, &original.root_path, "", &UnexpectedPlanner)
            .await,
        Err(CoreError::ProjectFolderChanged),
    );
}
