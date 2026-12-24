use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};

use devpulse_adapters::{
    GitInspector, LocalMonitorProbe, LocalProjectRoot, SqliteProjectRepository,
    inspect_terraform_root,
};
use devpulse_core::{
    CoreError, Project, ProjectRepository, ProjectService, ProjectSnapshot, RunReport, Scheduler,
    SessionService, TerraformCheckSummary,
};
use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;
use tokio::{
    sync::{Mutex, OwnedMutexGuard, mpsc},
    time::{MissedTickBehavior, interval},
};
use tracing_appender::non_blocking::WorkerGuard;
use uuid::Uuid;

use crate::terraform_check::TerraformChecks;
#[cfg(windows)]
use crate::{
    agent_ipc::{AgentEndpoint, AgentPipeServer, AgentReply, AgentRequest},
    agent_status,
};

#[cfg(windows)]
use crate::simulated_provider::{SimulatedProvider as DesktopSessionProvider, SimulationConfig};
#[cfg(not(windows))]
use devpulse_adapters::FakeSessionProvider as DesktopSessionProvider;

pub(crate) type DesktopSessions = SessionService<SqliteProjectRepository, DesktopSessionProvider>;
/// Closed at once on systems without the simulator.
pub(crate) type SessionReports = mpsc::Receiver<RunReport>;

pub(crate) type DesktopProjectService =
    ProjectService<SqliteProjectRepository, GitInspector, LocalProjectRoot>;

#[cfg(windows)]
struct AgentBridge(std::sync::Mutex<Option<AgentPipeServer>>);

#[cfg(windows)]
pub(crate) fn start_agent_bridge(app: &AppHandle) {
    let handle = app.clone();
    let server = tauri::async_runtime::block_on(async {
        let endpoint = AgentEndpoint::configured()?;
        AgentPipeServer::start(&endpoint, move |request| {
            let handle = handle.clone();
            async move { handle.state::<AppState>().agent_request(request).await }
        })
    });
    match server {
        Ok(server) => {
            app.manage(AgentBridge(std::sync::Mutex::new(Some(server))));
        }
        Err(_) => tracing::warn!("Devpulse agent bridge unavailable"),
    }
}

#[cfg(windows)]
pub(crate) fn stop_agent_bridge(app: &AppHandle) {
    if let Some(bridge) = app.try_state::<AgentBridge>() {
        let server = bridge
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(server) = server {
            tauri::async_runtime::block_on(server.shutdown());
        }
    }
}

const SCAN_INTERVAL: Duration = Duration::from_secs(2);
const CAPTURE_INTERVAL: Duration = Duration::from_secs(5 * 60);
const MONITOR_INTERVAL: Duration = Duration::from_secs(60);
const TERRAFORM_CHECK_INTERVAL: Duration = Duration::from_secs(5 * 60);

pub(crate) struct AppState {
    pub projects: DesktopProjectService,
    pub(crate) sessions: Arc<DesktopSessions>,
    pub(crate) repository: SqliteProjectRepository,
    pub dialogs: Mutex<()>,
    pub terraform_preview: Mutex<()>,
    activity: Mutex<HashMap<Uuid, Weak<Mutex<()>>>>,
    terraform_checks: Mutex<TerraformChecks>,
    refresh: Mutex<()>,
    _logs: WorkerGuard,
}

impl AppState {
    pub(crate) async fn new(
        data_dir: &Path,
    ) -> Result<(Self, SessionReports), Box<dyn std::error::Error>> {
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
        let (provider, reports) = session_provider(data_dir)?;
        let sessions = Arc::new(SessionService::awaiting_recovery(
            repository.clone(),
            provider,
        ));
        // Sessions are optional: a failed pass keeps their controls blocked and is retried
        // on the next session request, but must not stop the rest of the app opening.
        if sessions
            .recover(chrono::Utc::now().to_rfc3339())
            .await
            .is_err()
        {
            tracing::warn!("Simulated session recovery failed; session controls stay blocked");
        }
        let state = Self {
            sessions,
            projects,
            repository,
            dialogs: Mutex::new(()),
            terraform_preview: Mutex::new(()),
            activity: Mutex::new(HashMap::new()),
            terraform_checks: Mutex::default(),
            refresh: Mutex::new(()),
            _logs: guard,
        };
        Ok((state, reports))
    }

    /// Stops a project's sessions after its folder consent was withdrawn. Call with the
    /// project activity gate held, once the grant is already gone.
    pub(crate) async fn end_session_consent(&self, app: &AppHandle, project_id: Uuid) {
        if crate::session_runtime::stop_active(&self.sessions, project_id)
            .await
            .is_err()
        {
            tracing::warn!("Session stop could not be confirmed after folder consent changed");
        }
        crate::coding_sessions::changed(app, project_id);
    }

    pub(crate) async fn project(&self, id: Uuid) -> Result<Project, CoreError> {
        self.repository
            .project(id)
            .await?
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

    pub(crate) async fn terraform_check(
        &self,
        project_id: Uuid,
    ) -> Result<Option<TerraformCheckSummary>, CoreError> {
        let _activity = self.lock_activity(project_id).await;
        self.terraform_check_with_activity(project_id).await
    }

    /// Call with the project activity lock held.
    async fn terraform_check_with_activity(
        &self,
        project_id: Uuid,
    ) -> Result<Option<TerraformCheckSummary>, CoreError> {
        let project = self.project(project_id).await?;
        Ok(self.terraform_checks.lock().await.summary(&project))
    }

    #[cfg(windows)]
    async fn agent_request(&self, request: AgentRequest) -> AgentReply {
        match request {
            AgentRequest::ListProjects { limit, cursor } => {
                agent_status::list_projects(&self.repository, limit, cursor.as_deref()).await
            }
            AgentRequest::GetProjectStatus { project_id } => {
                let Ok(project_id) = Uuid::parse_str(&project_id) else {
                    return AgentReply::ProjectUnavailable;
                };
                agent_status::get_project_status(
                    &self.repository,
                    project_id,
                    async || self.lock_activity(project_id).await,
                    async || self.terraform_check_with_activity(project_id).await,
                )
                .await
            }
        }
    }

    /// Call with the project activity lock held after a successful trust or root change.
    pub(crate) async fn invalidate_terraform_check(&self, app: &AppHandle, project_id: Uuid) {
        self.terraform_checks.lock().await.invalidate(project_id);
        emit_terraform_check_changed(app, project_id);
    }

    async fn inspect_terraform(
        &self,
        app: &AppHandle,
        project_id: Uuid,
        key: Uuid,
    ) -> Result<(), CoreError> {
        let _activity = self.lock_activity(project_id).await;
        let project = self.project(project_id).await?;
        if !self.terraform_checks.lock().await.can_scan(&project, key) {
            return Ok(());
        }
        let root = project.root_path.clone();
        let result = tokio::task::spawn_blocking(move || inspect_terraform_root(&root))
            .await
            .map_err(|_| CoreError::InvalidProjectFolder)
            .and_then(|result| result);
        let completion = self
            .terraform_checks
            .lock()
            .await
            .complete(&project, key, result);
        if let Some(outcome) = completion {
            emit_terraform_check_changed(app, project_id);
            return outcome;
        }
        Ok(())
    }
}

/// Private run folders are only useful while their run lives, so none outlive a restart.
#[cfg(windows)]
fn session_provider(data_dir: &Path) -> io::Result<(DesktopSessionProvider, SessionReports)> {
    let work = data_dir.join("simulated-runs");
    if work.exists() && std::fs::remove_dir_all(&work).is_err() {
        tracing::warn!("Old simulated run folders could not be removed");
    }
    Ok(DesktopSessionProvider::new(SimulationConfig::installed(
        work,
    )?))
}

#[cfg(not(windows))]
fn session_provider(_: &Path) -> io::Result<(DesktopSessionProvider, SessionReports)> {
    Ok((DesktopSessionProvider::default(), mpsc::channel(1).1))
}

pub(crate) fn start_session_reports(app: &AppHandle, reports: SessionReports) {
    let sessions = Arc::downgrade(&app.state::<AppState>().sessions);
    let app = app.clone();
    tauri::async_runtime::spawn(crate::session_runtime::record_reports(
        sessions,
        reports,
        move |project_id| crate::coding_sessions::changed(&app, project_id),
    ));
}

#[derive(Clone, Serialize, Type, Event)]
pub(crate) struct SnapshotCaptured {
    project_id: Uuid,
}

#[derive(Clone, Serialize, Type, Event)]
pub(crate) struct MonitorsChecked {
    project_id: Uuid,
}

#[derive(Clone, Serialize, Type, Event)]
pub(crate) struct TerraformCheckChanged {
    project_id: Uuid,
}

fn emit_terraform_check_changed(app: &AppHandle, project_id: Uuid) {
    if (TerraformCheckChanged { project_id }).emit(app).is_err() {
        tracing::warn!(%project_id, "Terraform check window notification failed");
    }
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
    start_reminders(app.clone());
    start_periodic(app.clone(), ScheduledCheck::Snapshot, CAPTURE_INTERVAL);
    start_periodic(app.clone(), ScheduledCheck::Monitoring, MONITOR_INTERVAL);
    start_terraform_checks(app);
}

fn start_terraform_checks(app: AppHandle) {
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
                    tracing::warn!(%error, "Unable to load Terraform check projects");
                    continue;
                }
            };
            let owners = state.terraform_checks.lock().await.sync(&projects);
            scheduler
                .sync_targets_immediate(owners.keys().map(|key| (*key, TERRAFORM_CHECK_INTERVAL)));
            for task in scheduler.due_tasks() {
                let key = task.target_id();
                let Some(&project_id) = owners.get(&key) else {
                    scheduler.finish(task, false);
                    continue;
                };
                let result = state.inspect_terraform(&app, project_id, key).await;
                if let Err(error) = &result {
                    tracing::warn!(%project_id, %error, "Scheduled Terraform check failed");
                }
                scheduler.finish(task, result.is_ok());
            }
        }
    });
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

#[derive(Clone, Serialize, Type, Event)]
pub(crate) struct PlanningChanged {
    pub project_id: Option<Uuid>,
}
fn start_reminders(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut timer = interval(SCAN_INTERVAL);
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            let state = app.state::<AppState>();
            if crate::reminder_dispatch::reconcile(
                &state.repository,
                chrono::Utc::now().to_rfc3339(),
                || {
                    let _ = (PlanningChanged { project_id: None }).emit(&app);
                },
            )
            .await
            .is_err()
            {
                tracing::warn!("Unable to reconcile local reminders");
            }
        }
    });
}
