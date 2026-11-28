use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use devpulse_adapters::{GitInspector, LocalProjectRoot, SqliteProjectRepository};
use devpulse_core::{CoreError, Project, ProjectService, ProjectSnapshot, Scheduler};
use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;
use tokio::{
    sync::Mutex,
    time::{MissedTickBehavior, interval},
};
use tracing_appender::non_blocking::WorkerGuard;
use uuid::Uuid;

pub(crate) type DesktopProjectService =
    ProjectService<SqliteProjectRepository, GitInspector, LocalProjectRoot>;

const SCAN_INTERVAL: Duration = Duration::from_secs(2);
const CAPTURE_INTERVAL: Duration = Duration::from_secs(5 * 60);

pub(crate) struct AppState {
    pub projects: DesktopProjectService,
    pub dialogs: Mutex<()>,
    refresh: Mutex<()>,
    _logs: WorkerGuard,
}

impl AppState {
    pub(crate) async fn new(data_dir: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let appender = tracing_appender::rolling::Builder::new()
            .rotation(tracing_appender::rolling::Rotation::DAILY)
            .filename_prefix("devpulse")
            .filename_suffix("log")
            .max_log_files(7)
            .build(data_dir.join("logs"))?;
        let (writer, guard) = tracing_appender::non_blocking(appender);
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .with_writer(writer)
            .try_init()
            .map_err(io::Error::other)?;
        let repository = SqliteProjectRepository::open(&data_dir.join("devpulse.db")).await?;
        let projects = ProjectService::new(repository, GitInspector::discover(), LocalProjectRoot);
        Ok(Self {
            projects,
            dialogs: Mutex::new(()),
            refresh: Mutex::new(()),
            _logs: guard,
        })
    }

    pub(crate) async fn project(&self, id: Uuid) -> Result<Project, CoreError> {
        self.projects
            .list_projects()
            .await?
            .into_iter()
            .find(|project| project.id == id)
            .ok_or(CoreError::ProjectNotFound)
    }

    pub(crate) async fn capture(
        &self,
        app: &AppHandle,
        project_id: Uuid,
    ) -> Result<ProjectSnapshot, CoreError> {
        let snapshot = self.projects.capture_snapshot(project_id).await?;
        if (SnapshotCaptured { project_id }).emit(app).is_err() {
            tracing::warn!(%project_id, "Snapshot persisted but window notification failed");
        }
        Ok(snapshot)
    }

    pub(crate) async fn refresh_all(&self, app: &AppHandle) -> Result<u32, CoreError> {
        let Ok(_active) = self.refresh.try_lock() else {
            return Ok(0);
        };
        let mut captured = 0_u32;
        for project in self
            .projects
            .list_projects()
            .await?
            .into_iter()
            .filter(|project| project.trusted)
        {
            match self.capture(app, project.id).await {
                Ok(_) => captured = captured.saturating_add(1),
                Err(CoreError::NotTrusted) => {}
                Err(error) => {
                    tracing::warn!(project_id = %project.id, %error, "Manual refresh failed")
                }
            }
        }
        Ok(captured)
    }
}

#[derive(Clone, Serialize, Type, Event)]
pub(crate) struct SnapshotCaptured {
    project_id: Uuid,
}

pub(crate) fn data_directory(app: &AppHandle) -> Result<PathBuf, Box<dyn std::error::Error>> {
    match std::env::var_os("DEVPULSE_DATA_DIR") {
        Some(value) => {
            let path = PathBuf::from(value);
            if !path.is_absolute() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "DEVPULSE_DATA_DIR must be absolute",
                )
                .into());
            }
            Ok(path)
        }
        None => Ok(app.path().local_data_dir()?.join("Devpulse")),
    }
}

pub(crate) fn start_scheduler(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut scheduler = Scheduler::default();
        let mut timer = interval(SCAN_INTERVAL);
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            let state = app.state::<AppState>();
            let projects = match state.projects.list_projects().await {
                Ok(projects) => projects,
                Err(error) => {
                    tracing::warn!(%error, "Unable to load scheduled projects");
                    continue;
                }
            };
            scheduler.sync_targets(
                projects
                    .into_iter()
                    .filter(|project| project.trusted)
                    .map(|project| (project.id, CAPTURE_INTERVAL)),
            );
            for task in scheduler.due_tasks() {
                let project_id = task.target_id();
                let result = state.capture(&app, project_id).await;
                if let Err(error) = &result
                    && *error != CoreError::NotTrusted
                {
                    tracing::warn!(%project_id, %error, "Scheduled capture failed");
                }
                scheduler.finish(task, result.is_ok());
            }
        }
    });
}
