use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use devpulse_adapters::{
    GitInspector, LocalMonitorProbe, LocalProjectRoot, SqliteProjectRepository,
    inspect_terraform_project,
};
use devpulse_core::{
    CoreError, Project, ProjectRepository, ProjectService, ProjectSnapshot, RunReport, Scheduler,
    SessionProvider, SessionService, TerraformCheckSummary,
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

use crate::{
    activity_gate::ActivityGates,
    run_slots::RunSlots,
    session_hub::{ReadinessCheck, SessionHub, claude_is_open},
    terraform_check::TerraformChecks,
};
#[cfg(windows)]
use crate::{
    agent_ipc::{AgentEndpoint, AgentPipeServer, AgentReply, AgentRequest},
    agent_status,
    claude_provider::{
        ClaudeAdapter, ClaudeConfig, CliSource, EXIT_LIMIT, LaunchLimits, installed_readiness,
    },
    run_supervisor::{
        APPROVAL_DEADLINE, RunDraft, STALL_LIMIT, START_LIMIT, SupervisedProvider, SupervisorConfig,
    },
    simulated_provider::{SimulatedProvider, SimulationConfig},
};

pub(crate) type DesktopSessions = SessionHub<SqliteProjectRepository>;

/// What sessions do by themselves, until [`start_session_streams`] follows it.
pub(crate) struct SessionStreams {
    /// In the order of the services in the hub.
    reports: Vec<mpsc::Receiver<RunReport>>,
    #[cfg(windows)]
    drafts: mpsc::Receiver<RunDraft>,
}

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
const SESSION_EXPIRY_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) struct AppState {
    pub projects: DesktopProjectService,
    pub(crate) sessions: DesktopSessions,
    pub(crate) repository: SqliteProjectRepository,
    pub dialogs: Mutex<()>,
    pub terraform_preview: Mutex<()>,
    pub(crate) activity: ActivityGates,
    terraform_checks: Mutex<TerraformChecks>,
    refresh: Mutex<()>,
    _logs: WorkerGuard,
}

impl AppState {
    pub(crate) async fn new(
        data_dir: &Path,
    ) -> Result<(Self, SessionStreams), Box<dyn std::error::Error>> {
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
        let (sessions, streams) = session_hub(data_dir, &repository)?;
        // Sessions are optional: a failure is logged and tried again, recovery on the next
        // session request and removal with the daily one, but must not stop the app opening.
        let _ = sessions.start(chrono::Utc::now()).await;
        let state = Self {
            sessions,
            projects,
            repository,
            dialogs: Mutex::new(()),
            terraform_preview: Mutex::new(()),
            activity: ActivityGates::default(),
            terraform_checks: Mutex::default(),
            refresh: Mutex::new(()),
            _logs: guard,
        };
        Ok((state, streams))
    }

    /// Stops a project's sessions after its folder consent was withdrawn. Call with the
    /// project activity gate held, once the grant is already gone.
    pub(crate) async fn end_session_consent(&self, app: &AppHandle, project_id: Uuid) {
        if self.sessions.stop_project(project_id).await.is_err() {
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
        self.activity.lock(id).await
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
        let result = tokio::task::spawn_blocking(move || inspect_terraform_project(&root))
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

fn connect(
    repository: &SqliteProjectRepository,
    providers: Vec<Box<dyn SessionProvider>>,
    check_claude: ReadinessCheck,
    runs: Vec<RunSlots>,
) -> DesktopSessions {
    let service = |provider| SessionService::awaiting_recovery(repository.clone(), provider);
    let services = providers.into_iter().map(service).map(Arc::new).collect();
    let open = claude_is_open();
    SessionHub::new(repository.clone(), services, open, check_claude, runs)
}

#[cfg(windows)]
fn session_hub(
    data_dir: &Path,
    repository: &SqliteProjectRepository,
) -> io::Result<(DesktopSessions, SessionStreams)> {
    // Private run folders are only useful while their run lives, so none outlive a restart.
    let work = data_dir.join("simulated-runs");
    if work.exists() && std::fs::remove_dir_all(&work).is_err() {
        tracing::warn!("Old simulated run folders could not be removed");
    }
    let (simulated_runs, claude_runs) = (RunSlots::unlimited(), RunSlots::limited());
    let (simulation, simulation_reports) =
        SimulatedProvider::counting(SimulationConfig::installed(work)?, simulated_runs.clone());

    let helper = std::env::current_exe()?.with_file_name("devpulse-approvals.exe");
    let stored = Arc::new(repository.clone());
    let (sender, drafts) = mpsc::channel(16);
    let adapter = ClaudeAdapter::new(ClaudeConfig {
        cli: CliSource::Installed,
        helper: helper.clone(),
        work: data_dir.join("claude-runs"),
        stored: stored.clone(),
        limits: LaunchLimits::default(),
    });
    let limits = SupervisorConfig {
        approval_deadline: APPROVAL_DEADLINE,
        exit_limit: EXIT_LIMIT,
        start_limit: START_LIMIT,
        stall_limit: STALL_LIMIT,
        drafts: Some(sender),
        slots: claude_runs.clone(),
    };
    let (claude, claude_reports) = SupervisedProvider::with_adapter(adapter, limits);

    let folder = data_dir.to_owned();
    let check_claude = move || -> std::pin::Pin<Box<dyn Future<Output = _> + Send>> {
        let (stored, helper, folder) = (stored.clone(), helper.clone(), folder.clone());
        Box::pin(async move { installed_readiness(&*stored, &helper, &folder).await })
    };
    let providers: Vec<Box<dyn SessionProvider>> = vec![Box::new(simulation), Box::new(claude)];
    let runs = vec![simulated_runs, claude_runs];
    let hub = connect(repository, providers, Box::new(check_claude), runs);
    let reports = vec![simulation_reports, claude_reports];
    Ok((hub, SessionStreams { reports, drafts }))
}

/// Without processes to supervise, only the simulation exists, and it reports nothing by itself.
#[cfg(not(windows))]
fn session_hub(
    _: &Path,
    repository: &SqliteProjectRepository,
) -> io::Result<(DesktopSessions, SessionStreams)> {
    use crate::claude_readiness::ReadinessState::NotInstalled;
    let simulation = Box::new(devpulse_adapters::FakeSessionProvider::default());
    let check_claude = Box::new(|| -> std::pin::Pin<Box<dyn Future<Output = _> + Send>> {
        Box::pin(async { NotInstalled.into() })
    });
    let hub = connect(repository, vec![simulation], check_claude, vec![]);
    Ok((hub, SessionStreams { reports: vec![] }))
}

pub(crate) fn start_session_streams(app: &AppHandle, streams: SessionStreams) {
    let state = app.state::<AppState>();
    for (service, reports) in state.sessions.services().iter().zip(streams.reports) {
        let app = app.clone();
        tauri::async_runtime::spawn(crate::session_runtime::record_reports(
            Arc::downgrade(service),
            reports,
            move |project_id| crate::coding_sessions::changed(&app, project_id),
        ));
    }
    #[cfg(windows)]
    {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let session = |draft: &RunDraft| draft.session_id;
            let show = |draft| crate::coding_sessions::show_draft(&app, draft);
            crate::session_runtime::forward_drafts(streams.drafts, session, show).await;
        });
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
    start_terraform_checks(app.clone());
    start_session_expiry(app);
}

fn start_session_expiry(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let removed = || crate::coding_sessions::any_changed(&app);
        state
            .sessions
            .keep_removing_expired(SESSION_EXPIRY_INTERVAL, chrono::Utc::now, removed)
            .await;
    });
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
