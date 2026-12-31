//! Runs the Claude adapter with a fake CLI, the real approval helper, a real pipe and a real
//! database.
use super::session_runtime;
use devpulse_adapters::SqliteProjectRepository;
use devpulse_core::*;
use devpulse_desktop::{
    claude_provider::{ClaudeAdapter, ClaudeConfig, CliSource, LaunchLimits},
    run_slots::RunSlots,
    run_supervisor::{SupervisedProvider, SupervisorConfig},
};
use std::{
    fs,
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::time::timeout;
use uuid::Uuid;

/// Valid on Windows, and awkward for command lines, JSON and shells.
pub const AWKWARD: &str = "Año nuevo 日本 'x' & (1) %PATH%";
pub const HELPER_LOST: &str =
    "The approval helper stopped during this run, so its outcome is unknown.";
pub const ORIGINAL: &str = "status: draft\n";
pub const UNKNOWN: (SessionState, RunOutcome) = (SessionState::Interrupted, RunOutcome::Unknown);
pub const SUCCEEDED: (SessionState, RunOutcome) = (SessionState::Idle, RunOutcome::Succeeded);
pub const DENIED: (SessionState, RunOutcome) = (SessionState::Idle, RunOutcome::Denied);
pub const REFUSED: (SessionState, RunOutcome) = (SessionState::Idle, RunOutcome::Refused);
pub const IDLE_FAILED: (SessionState, RunOutcome) = (SessionState::Idle, RunOutcome::Failed);
pub const LONG: Duration = Duration::from_secs(60);
pub type Provider = SupervisedProvider<ClaudeAdapter>;

pub struct Project {
    pub id: Uuid,
    pub task: Uuid,
    /// Without the `\\?\` prefix.
    pub folder: PathBuf,
}

pub struct World {
    pub repo: SqliteProjectRepository,
    pub work: PathBuf,
    pub projects: Vec<Project>,
    pub service: Arc<SessionService<SqliteProjectRepository, Provider>>,
    /// Dropped last, once nothing uses it.
    pub dir: tempfile::TempDir,
}

pub fn limits() -> SupervisorConfig {
    SupervisorConfig {
        approval_deadline: LONG,
        exit_limit: Duration::from_secs(10),
        start_limit: LONG,
        stall_limit: LONG,
        drafts: None,
        slots: RunSlots::limited(),
    }
}

pub fn plain(path: &Path) -> PathBuf {
    path.to_str().unwrap().trim_start_matches(r"\\?\").into()
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

pub fn config(repo: &SqliteProjectRepository, work: &Path) -> ClaudeConfig {
    ClaudeConfig {
        cli: CliSource::Test(env!("CARGO_BIN_EXE_devpulse-fake-claude").into()),
        helper: env!("CARGO_BIN_EXE_devpulse-approvals").into(),
        work: work.into(),
        stored: Arc::new(repo.clone()),
        limits: LaunchLimits::default(),
    }
}

impl World {
    pub async fn new() -> Self {
        Self::with(1, limits(), |_| {}).await
    }

    pub async fn with(
        projects: usize,
        limits: SupervisorConfig,
        change: impl FnOnce(&mut ClaudeConfig),
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        // Without the short names that a temporary folder can have.
        let root = plain(&dir.path().canonicalize().unwrap()).join(AWKWARD);
        fs::create_dir(&root).unwrap();
        let repo = SqliteProjectRepository::open(&root.join("devpulse.db"))
            .await
            .unwrap();
        let mut added = vec![];
        for number in 0..projects {
            added.push(add_project(&repo, &root.join(format!("project {number}"))).await);
        }
        let work = root.join("claude-runs");
        let mut config = config(&repo, &work);
        change(&mut config);
        let service = connect(&repo, config, limits);
        Self {
            repo,
            work,
            projects: added,
            service,
            dir,
        }
    }

    pub async fn try_start(
        &self,
        project: usize,
        prompt: &str,
    ) -> Result<CodingSession, SessionError> {
        let Project { id, task, .. } = self.projects[project];
        let start = CommandKind::Start {
            prompt: prompt.into(),
        };
        self.service
            .execute(id, Some(task), None, Uuid::new_v4(), start, now())
            .await
    }

    pub async fn start(&self, prompt: &str) -> CodingSession {
        self.try_start(0, prompt).await.unwrap()
    }

    pub async fn send(&self, session: &CodingSession, kind: CommandKind) -> CodingSession {
        let (project, id) = (session.project_id, Some(session.id));
        self.service
            .execute(project, None, id, Uuid::new_v4(), kind, now())
            .await
            .unwrap()
    }

    pub async fn resume(&self, session: &CodingSession, prompt: &str) -> CodingSession {
        let prompt = prompt.into();
        self.send(session, CommandKind::Resume { prompt }).await
    }

    pub async fn stop(&self, session: &CodingSession) -> CodingSession {
        self.send(session, CommandKind::Stop).await
    }

    pub async fn session(&self, session: &CodingSession) -> CodingSession {
        let snapshot = self.repo.snapshot(session.project_id, session.id).await;
        snapshot.unwrap().session
    }

    pub async fn settled(&self, session: &CodingSession) -> CodingSession {
        eventually("the run to end", || async {
            let session = self.session(session).await;
            session.state.is_settled().then_some(session)
        })
        .await
    }

    /// Everything stored about the session, except what commands did.
    pub async fn history(&self, session: &CodingSession) -> Vec<SessionEventPayload> {
        let snapshot = self.repo.snapshot(session.project_id, session.id).await;
        let mut cursor = snapshot.unwrap().cursor;
        cursor.after_seq = "0".into();
        let page = self.repo.page(session.project_id, cursor, 100).await;
        let page = page.unwrap();
        assert!(!page.has_more);
        let events = page.events.into_iter().map(|event| event.payload);
        events
            .filter(|payload| !matches!(payload, SessionEventPayload::CommandChanged { .. }))
            .collect()
    }

    pub async fn output(&self, session: &CodingSession) -> Vec<String> {
        let history = self.history(session).await.into_iter();
        history
            .filter_map(|payload| match payload {
                SessionEventPayload::OutputAdded { text } => Some(text),
                _ => None,
            })
            .collect()
    }

    pub async fn errors(&self, session: &CodingSession) -> Vec<String> {
        let history = self.history(session).await.into_iter();
        history
            .filter_map(|payload| match payload {
                SessionEventPayload::ErrorReported { message } => Some(message),
                _ => None,
            })
            .collect()
    }

    pub fn file(&self) -> String {
        self.file_of(0)
    }

    pub fn file_of(&self, project: usize) -> String {
        fs::read_to_string(self.projects[project].folder.join("example.txt")).unwrap()
    }

    /// The request of this session that waits for the user.
    pub async fn asked(&self, session: &CodingSession) -> SessionApproval {
        eventually("an approval request", || async {
            let waiting = self.repo.list_approvals().await.unwrap();
            waiting
                .into_iter()
                .find(|approval| approval.session_id == session.id)
        })
        .await
    }

    pub async fn reply(
        &self,
        approval: &SessionApproval,
        decision: Decision,
    ) -> Result<CodingSession, SessionError> {
        let session = Some(approval.session_id);
        let kind = reply(approval, decision);
        self.service
            .execute(
                approval.project_id,
                None,
                session,
                Uuid::new_v4(),
                kind,
                now(),
            )
            .await
    }

    pub fn run_folder(&self, session: &CodingSession) -> PathBuf {
        self.work.join(session.run_id.to_string())
    }

    /// Runs one prompt until it ends, and checks that it left nothing behind.
    pub async fn run(&self, prompt: &str) -> CodingSession {
        let started = self.start(prompt).await;
        let ended = self.settled(&started).await;
        self.assert_nothing_left().await;
        ended
    }

    pub async fn assert_nothing_left(&self) {
        assert_eq!(self.service.provider.processes().unwrap(), 0);
        for project in &self.projects {
            // Windows refuses to rename a folder while any process works in it. It can take
            // some milliseconds to release the folder of a process that has ended.
            let probe = project.folder.with_extension("probe");
            eventually("every process to end", || async {
                fs::rename(&project.folder, &probe).ok()
            })
            .await;
            fs::rename(&probe, &project.folder).unwrap();
        }
        eventually("the run folder to be removed", || async {
            (run_folders(&self.work) == 0).then_some(())
        })
        .await;
    }
}

pub fn run_folders(work: &Path) -> usize {
    fs::read_dir(work).map_or(0, Iterator::count)
}

pub fn connect(
    repo: &SqliteProjectRepository,
    config: ClaudeConfig,
    limits: SupervisorConfig,
) -> Arc<SessionService<SqliteProjectRepository, Provider>> {
    let (provider, reports) = SupervisedProvider::with_adapter(ClaudeAdapter::new(config), limits);
    let service = Arc::new(SessionService::new(repo.clone(), provider));
    tokio::spawn(session_runtime::record_reports(
        Arc::downgrade(&service),
        reports,
        |_| {},
    ));
    service
}

pub async fn add_project(repo: &SqliteProjectRepository, folder: &Path) -> Project {
    fs::create_dir(folder).unwrap();
    fs::write(folder.join("example.txt"), ORIGINAL).unwrap();
    register_project(repo, folder).await
}

/// Adds an existing folder, with consent to use Claude in it.
pub async fn register_project(repo: &SqliteProjectRepository, folder: &Path) -> Project {
    let id = Uuid::new_v4();
    // As the app stores it: resolved, with the `\\?\` prefix.
    let root = folder.canonicalize().unwrap();
    repo.insert_project(&devpulse_core::Project {
        id,
        name: "Fixture".into(),
        root_path: root.clone(),
        trusted: true,
    })
    .await
    .unwrap();
    let task = TaskInput {
        title: "Task".into(),
        details: String::new(),
        status: TaskStatus::Todo,
        due_date: None,
        milestone_id: None,
        reminder: None,
    };
    let task = repo.save_project_task(id, None, None, task, now()).await;
    allow(repo, id, &root).await.unwrap();
    Project {
        id,
        task: task.unwrap().id,
        folder: plain(&root),
    }
}

pub async fn allow(repo: &SqliteProjectRepository, id: Uuid, root: &Path) -> Option<SessionGrant> {
    let root = root.to_str().unwrap().into();
    let provider = SessionProviderKind::Claude;
    repo.set_grant(id, provider, true, root, CLAUDE_DISCLOSURE_VERSION)
        .await
        .unwrap()
}

pub async fn eventually<T, F: Future<Output = Option<T>>>(what: &str, check: impl Fn() -> F) -> T {
    let waiting = async {
        loop {
            if let Some(value) = check().await {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(Duration::from_secs(30), waiting)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

pub fn ending(session: &CodingSession) -> (SessionState, RunOutcome) {
    (session.state.clone(), session.outcome.clone())
}

pub fn reply(approval: &SessionApproval, decision: Decision) -> CommandKind {
    CommandKind::Reply {
        approval_id: approval.id,
        expected_revision: approval.revision,
        decision,
    }
}
