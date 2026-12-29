use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use async_trait::async_trait;
use devpulse_adapters::{
    LocalProjectRoot, SqliteProjectRepository, TerraformRootStatus, discover_terraform_modules,
    inspect_terraform_project,
};
use devpulse_core::{
    CoreError, GitStatusReport, Project, ProjectService, TerraformOutcome, TerraformPlanner,
    TerraformPreview, TerraformPreviewTarget, VcsInspector,
};
use tempfile::TempDir;

struct NoGit;

#[async_trait]
impl VcsInspector for NoGit {
    async fn inspect(&self, _: &Path) -> Result<GitStatusReport, CoreError> {
        panic!("Choosing a Terraform directory must not run Git")
    }
}

/// Records where a preview would run. No Terraform process is ever started.
#[derive(Default)]
struct FakePlanner(Mutex<Vec<PathBuf>>);

#[async_trait]
impl TerraformPlanner for FakePlanner {
    async fn preview(&self, project: &Project, directory: &Path) -> TerraformPreview {
        assert!(directory.starts_with(&project.root_path));
        self.0.lock().unwrap().push(directory.to_owned());
        TerraformPreview {
            outcome: TerraformOutcome::Failed,
            counts: None,
        }
    }
}

type Service = ProjectService<SqliteProjectRepository, NoGit, LocalProjectRoot>;

struct Fixture {
    temp: TempDir,
    service: Service,
    project: Project,
    planner: FakePlanner,
}

fn put(root: &Path, relative: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "# Configuration").unwrap();
}

fn link(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .status()
            .unwrap()
            .success()
    );
}

async fn open(temp: &TempDir) -> Service {
    let repo = SqliteProjectRepository::open(&temp.path().join("devpulse.db"))
        .await
        .unwrap();
    ProjectService::new(repo, NoGit, LocalProjectRoot)
}

async fn trusted(files: &[&str]) -> Fixture {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("project");
    fs::create_dir(&root).unwrap();
    for file in files {
        put(&root, file);
    }
    let service = open(&temp).await;
    let project = service.register_project(&root).await.unwrap();
    let project = service.set_project_trust(project.id, true).await.unwrap();
    Fixture {
        temp,
        service,
        project,
        planner: FakePlanner::default(),
    }
}

impl Fixture {
    async fn target(&self) -> TerraformPreviewTarget {
        self.service
            .terraform_target(self.project.id)
            .await
            .unwrap()
    }

    async fn select(&self, directory: &str) -> Result<TerraformPreviewTarget, CoreError> {
        self.service
            .select_terraform_directory(self.project.id, directory)
            .await
    }

    /// Previews what the user confirmed and returns the recorded directory.
    async fn preview(&self, directory: &str) -> Result<Option<String>, CoreError> {
        self.service
            .preview_terraform(
                self.project.id,
                &self.project.root_path,
                directory,
                &self.planner,
            )
            .await
            .map(|run| run.working_directory)
    }

    fn planned(&self) -> Vec<PathBuf> {
        self.planner.0.lock().unwrap().clone()
    }
}

fn target(directory: Option<&str>, selected: bool, available: bool) -> TerraformPreviewTarget {
    TerraformPreviewTarget {
        directory: directory.map(str::to_owned),
        selected,
        available,
    }
}

#[tokio::test]
async fn a_root_only_project_previews_its_root_without_a_selection() {
    let fixture = trusted(&["main.tf"]).await;
    assert_eq!(fixture.target().await, target(Some(""), false, true));
    assert_eq!(fixture.preview("").await, Ok(Some(String::new())));
    assert_eq!(
        fixture.planned(),
        std::slice::from_ref(&fixture.project.root_path)
    );
}

#[tokio::test]
async fn nested_configuration_is_never_chosen_for_the_user() {
    let fixture = trusted(&["live/shared/main.tf", "live/staging/main.tf"]).await;
    assert_eq!(fixture.target().await, target(None, false, false));
    assert_eq!(
        fixture.preview("").await,
        Err(CoreError::TerraformDirectoryRequired)
    );
    assert_eq!(
        fixture.preview("live/shared").await,
        Err(CoreError::TerraformDirectoryChanged)
    );
    assert!(fixture.planned().is_empty());
}

#[tokio::test]
async fn the_selected_directory_survives_a_restart_and_labels_each_run() {
    let mut fixture = trusted(&["live/shared/main.tf", "live/staging/main.tf.json"]).await;
    fixture.select("live/shared").await.unwrap();
    assert_eq!(
        fixture.preview("live/shared").await,
        Ok(Some("live/shared".to_owned()))
    );
    assert_eq!(
        fixture.select("live/staging").await,
        Ok(target(Some("live/staging"), true, true))
    );

    fixture.service = open(&fixture.temp).await;
    assert_eq!(
        fixture.target().await,
        target(Some("live/staging"), true, true)
    );
    fixture.preview("live/staging").await.unwrap();
    let history: Vec<_> = fixture
        .service
        .list_terraform_runs(fixture.project.id)
        .await
        .unwrap()
        .into_iter()
        .map(|run| run.working_directory.unwrap())
        .collect();
    assert_eq!(history, ["live/staging", "live/shared"]);
    let root = &fixture.project.root_path;
    assert_eq!(
        fixture.planned(),
        [
            root.join("live").join("shared"),
            root.join("live").join("staging")
        ]
    );
}

#[tokio::test]
async fn a_confirmation_for_another_directory_never_runs() {
    let fixture = trusted(&["main.tf", "live/main.tf"]).await;
    fixture.select("live").await.unwrap();
    assert_eq!(
        fixture.preview("").await,
        Err(CoreError::TerraformDirectoryChanged)
    );
    assert!(fixture.planned().is_empty());
}

#[tokio::test]
async fn a_missing_selection_is_reported_instead_of_falling_back() {
    let fixture = trusted(&["main.tf", "live/main.tf"]).await;
    fixture.select("live").await.unwrap();
    // The folder still exists here, but it no longer holds configuration.
    fs::remove_file(fixture.project.root_path.join("live/main.tf")).unwrap();
    for _ in 0..2 {
        assert_eq!(fixture.target().await, target(Some("live"), true, false));
        assert_eq!(
            fixture.preview("live").await,
            Err(CoreError::TerraformDirectoryUnavailable)
        );
        let _ = fs::remove_dir(fixture.project.root_path.join("live"));
    }
    assert!(fixture.planned().is_empty());
    assert!(
        fixture
            .service
            .list_terraform_runs(fixture.project.id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_selection_replaced_by_a_link_never_runs() {
    let fixture = trusted(&["live/main.tf"]).await;
    fixture.select("live").await.unwrap();
    let live = fixture.project.root_path.join("live");
    let outside = fixture.temp.path().join("outside");
    fs::rename(&live, &outside).unwrap();
    link(&outside, &live);
    assert_eq!(fixture.target().await, target(Some("live"), true, false));
    assert_eq!(
        fixture.preview("live").await,
        Err(CoreError::TerraformDirectoryUnavailable)
    );
    assert!(fixture.planned().is_empty());
}

#[tokio::test]
async fn directories_outside_the_project_or_scan_rules_are_rejected() {
    let fixture = trusted(&[
        "live/main.tf",
        "empty/readme.md",
        "clone/stack/main.tf",
        "live/.terraform/modules/copy/main.tf",
    ])
    .await;
    let root = &fixture.project.root_path;
    fs::write(root.join("clone/.git"), "gitdir: elsewhere").unwrap();
    put(fixture.temp.path(), "outside/stack/main.tf");
    let outside = fixture.temp.path().join("outside");
    link(&outside, &root.join("linked"));
    let absolute = outside.to_str().unwrap().to_owned();
    let absolute_inside = root.join("live").to_str().unwrap().to_owned();
    for directory in [
        "../outside/stack",
        "live/../../outside/stack",
        "live/../live",
        "./live",
        "live/",
        "/live",
        "live\\nested",
        "live:stream",
        "linked/stack",
        "clone/stack",
        "live/.terraform/modules/copy",
        "empty",
        "missing",
        "",
        &absolute,
        &absolute_inside,
        &"a/".repeat(400),
    ] {
        assert_eq!(
            fixture.select(directory).await,
            Err(CoreError::TerraformDirectoryUnavailable),
            "{directory}"
        );
    }
    #[cfg(windows)]
    for alias in ["LIVE", "live.", "live "] {
        assert_eq!(
            fixture.select(alias).await,
            Err(CoreError::TerraformDirectoryUnavailable),
            "{alias}"
        );
    }
    assert_eq!(fixture.target().await, target(None, false, false));
}

#[tokio::test]
async fn directory_selection_requires_trust() {
    let fixture = trusted(&["live/main.tf"]).await;
    fixture
        .service
        .set_project_trust(fixture.project.id, false)
        .await
        .unwrap();
    assert_eq!(fixture.select("live").await, Err(CoreError::NotTrusted));
    assert_eq!(
        fixture.service.terraform_target(fixture.project.id).await,
        Err(CoreError::NotTrusted)
    );
    assert_eq!(fixture.preview("live").await, Err(CoreError::NotTrusted));
}

#[tokio::test]
async fn a_moved_project_checks_its_selection_against_the_new_folder() {
    let mut fixture = trusted(&["main.tf", "live/main.tf"]).await;
    fixture.select("live").await.unwrap();
    let id = fixture.project.id;
    let replacement = fixture.temp.path().join("replacement");
    put(&replacement, "main.tf");
    fixture
        .service
        .relocate_project(id, &replacement)
        .await
        .unwrap();
    fixture.project = fixture.service.set_project_trust(id, true).await.unwrap();

    assert_eq!(fixture.target().await, target(Some("live"), true, false));
    assert_eq!(
        fixture.preview("live").await,
        Err(CoreError::TerraformDirectoryUnavailable)
    );
    put(&replacement, "live/main.tf");
    assert_eq!(fixture.target().await, target(Some("live"), true, true));
    fixture.preview("live").await.unwrap();
    assert_eq!(fixture.planned(), [fixture.project.root_path.join("live")]);
}

/// Returns false where Windows does not let this user create file links.
fn link_file(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let result = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let result = std::os::windows::fs::symlink_file(target, link);
    match result {
        Ok(()) => true,
        // ERROR_PRIVILEGE_NOT_HELD
        Err(error) if cfg!(windows) && error.raw_os_error() == Some(1314) => {
            eprintln!("skipped: creating file links needs Developer Mode or elevation");
            false
        }
        Err(error) => panic!("could not create a file link: {error}"),
    }
}

#[tokio::test]
async fn a_directory_whose_configuration_is_a_linked_file_can_be_previewed() {
    let fixture = trusted(&["live/readme.md"]).await;
    let root = &fixture.project.root_path;
    put(fixture.temp.path(), "shared/main.tf");
    let shared = fixture.temp.path().join("shared/main.tf");
    if !link_file(&shared, &root.join("main.tf")) || !link_file(&shared, &root.join("live/main.tf"))
    {
        return;
    }

    let found = discover_terraform_modules(root).unwrap();
    assert_eq!(found.directories, ["", "live"]);
    assert_eq!(
        inspect_terraform_project(root).unwrap().root,
        TerraformRootStatus::Warnings
    );
    assert_eq!(fixture.target().await, target(Some(""), false, true));
    fixture.select("live").await.unwrap();
    fixture.preview("live").await.unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn a_linked_folder_named_like_configuration_is_not_configuration() {
    let fixture = trusted(&["live/readme.md"]).await;
    let root = &fixture.project.root_path;
    let outside = fixture.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    link(&outside, &root.join("live/folder.tf"));
    assert!(
        discover_terraform_modules(root)
            .unwrap()
            .directories
            .is_empty()
    );
    assert_eq!(
        fixture.select("live").await,
        Err(CoreError::TerraformDirectoryUnavailable)
    );
}

#[cfg(windows)]
#[tokio::test]
async fn a_directory_too_long_for_a_process_is_rejected_before_a_preview() {
    use std::os::windows::ffi::OsStrExt;

    let fixture = trusted(&[]).await;
    let root = &fixture.project.root_path;
    let units = |path: &Path| path.as_os_str().encode_wide().count();
    let sized = |length: usize| {
        let parent = "p".repeat(100);
        let used = units(&root.join(&parent)) + 1;
        format!("{parent}/{}", "d".repeat(length - used))
    };
    let (longest, too_long) = (sized(258), sized(259));
    for directory in [&longest, &too_long] {
        put(root, &format!("{directory}/main.tf"));
    }
    assert_eq!(units(&root.join(&longest)), 258);

    // The accepted length must be one that Windows really starts a process in.
    let folder = fs::canonicalize(root.join(&longest)).unwrap();
    assert!(
        std::process::Command::new("where.exe")
            .arg("/?")
            .current_dir(&folder)
            .output()
            .is_ok()
    );
    fixture.select(&longest).await.unwrap();
    assert_eq!(
        fixture.select(&too_long).await,
        Err(CoreError::TerraformDirectoryTooLong)
    );

    // A selection can become too long when its project moves.
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(fixture.temp.path().join("devpulse.db")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE terraform_directories SET directory = ?")
        .bind(&too_long)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(fixture.target().await, target(Some(&too_long), true, false));
    assert_eq!(
        fixture.preview(&too_long).await,
        Err(CoreError::TerraformDirectoryTooLong)
    );
    assert!(fixture.planned().is_empty());
}
