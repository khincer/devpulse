use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};

use devpulse_adapters::{
    GitInspector, LocalMonitorProbe, LocalProjectRoot, SqliteProjectRepository,
};
use devpulse_core::{CoreError, Project, ProjectService, ProjectSnapshot, Scheduler};
use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;
use tokio::{
    sync::{Mutex, OwnedMutexGuard},
    time::{MissedTickBehavior, interval},
};
use tracing_appender::non_blocking::WorkerGuard;
use uuid::Uuid;

pub(crate) type DesktopProjectService =
    ProjectService<SqliteProjectRepository, GitInspector, LocalProjectRoot>;

const SCAN_INTERVAL: Duration = Duration::from_secs(2);
const CAPTURE_INTERVAL: Duration = Duration::from_secs(5 * 60);
const MONITOR_INTERVAL: Duration = Duration::from_secs(60);

pub(crate) struct AppState {
    pub projects: DesktopProjectService,
    pub(crate) note_repository: SqliteProjectRepository,
    pub dialogs: Mutex<()>,
    pub terraform_preview: Mutex<()>,
    activity: Mutex<HashMap<Uuid, Weak<Mutex<()>>>>,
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
        let projects = ProjectService::new(
            repository.clone(),
            GitInspector::discover(),
            LocalProjectRoot,
        );
        Ok(Self {
            projects,
            note_repository: repository,
            dialogs: Mutex::new(()),
            terraform_preview: Mutex::new(()),
            activity: Mutex::new(HashMap::new()),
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

    pub(crate) async fn lock_activity(&self, id: Uuid) -> OwnedMutexGuard<()> {
        let mut gates = self.activity.lock().await;
        gates.retain(|_, gate| gate.strong_count() > 0);
        let gate = gates.get(&id).and_then(Weak::upgrade).unwrap_or_else(|| {
            let gate = Arc::new(Mutex::new(()));
            gates.insert(id, Arc::downgrade(&gate));
            gate
        });
        drop(gates);
        gate.lock_owned().await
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

    pub(crate) async fn check_monitors(
        &self,
        app: &AppHandle,
        project_id: Uuid,
    ) -> Result<u32, CoreError> {
        let checked = self
            .projects
            .check_monitors(project_id, &LocalMonitorProbe)
            .await?;
        if checked > 0 && (MonitorsChecked { project_id }).emit(app).is_err() {
            tracing::warn!(%project_id, "Monitor observations persisted but window notification failed");
        }
        Ok(checked)
    }
}

#[derive(Clone, Serialize, Type, Event)]
pub(crate) struct SnapshotCaptured {
    project_id: Uuid,
}

#[derive(Clone, Serialize, Type, Event)]
pub(crate) struct MonitorsChecked {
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
    start_periodic(app.clone(), ScheduledCheck::Snapshot, CAPTURE_INTERVAL);
    start_periodic(app, ScheduledCheck::Monitoring, MONITOR_INTERVAL);
}

#[derive(Clone, Copy, Debug)]
enum ScheduledCheck {
    Snapshot,
    Monitoring,
}

fn start_periodic(app: AppHandle, check: ScheduledCheck, cadence: Duration) {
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
                    .map(|project| (project.id, cadence)),
            );
            for task in scheduler.due_tasks() {
                let project_id = task.target_id();
                let result = match check {
                    ScheduledCheck::Snapshot => state.capture(&app, project_id).await.map(|_| ()),
                    ScheduledCheck::Monitoring => {
                        state.check_monitors(&app, project_id).await.map(|_| ())
                    }
                };
                if let Err(error) = &result
                    && *error != CoreError::NotTrusted
                {
                    tracing::warn!(%project_id, ?check, %error, "Scheduled check failed");
                }
                scheduler.finish(task, result.is_ok());
            }
        }
    });
}
