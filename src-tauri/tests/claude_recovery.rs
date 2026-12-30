//! What is left of Claude sessions when Devpulse closes, crashes or stays open for weeks. A crash
//! is a real one: another process runs the sessions and is killed. A fake CLI takes the place of
//! Claude Code.
#![cfg(windows)]
#[path = "../src/session_runtime.rs"]
#[allow(dead_code)]
mod session_runtime;
#[path = "support/claude.rs"]
#[allow(dead_code)]
mod support;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use devpulse_adapters::{FakeSessionProvider, SqliteProjectRepository};
use devpulse_core::*;
use devpulse_desktop::{
    claude_cli::{Checks, Lookup},
    claude_provider::ClaudeAdapter,
    claude_readiness::{ClaudeReadiness, ReadinessState},
    run_slots::RunSlots,
    run_supervisor::{RunAdapter, SupervisedProvider, SupervisorConfig},
    session_hub::{SessionHub, Target},
};
use std::{
    fs::{self, File},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use support::*;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time::timeout,
};
use uuid::Uuid;

const PIPE: &str = r"\\.\pipe\devpulse-approval-00000000-0000-4000-8000-000000000001";
const PROMPTS: &str = "DEVPULSE_RECOVERY_PROMPTS";

// Devpulse, before and after it is started again

/// Counts what is asked of the provider. Nothing else can make it start a process for a session.
struct Counted {
    provider: Arc<Provider>,
    asked: Arc<AtomicUsize>,
}

#[async_trait]
impl SessionProvider for Counted {
    fn kind(&self) -> SessionProviderKind {
        self.provider.kind()
    }

    fn launch_timeout(&self) -> Duration {
        self.provider.launch_timeout()
    }

    async fn dispatch(
        &self,
        operation: SessionOperation,
        session: CodingSession,
    ) -> Result<Vec<ProviderEvent>, SessionError> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.provider.dispatch(operation, session).await
    }

    async fn inspect(
        &self,
        operation: SessionOperation,
        session: CodingSession,
    ) -> Result<ProviderTruth, SessionError> {
        self.provider.inspect(operation, session).await
    }

    async fn inspect_session(&self, session: CodingSession) -> Result<ProviderTruth, SessionError> {
        self.provider.inspect_session(session).await
    }

    fn permissions_durable(&self) -> bool {
        self.provider.permissions_durable()
    }
}

/// Devpulse with an open gate, as `AppState::new` puts it together.
struct App {
    repo: SqliteProjectRepository,
    work: PathBuf,
    hub: Arc<SessionHub<SqliteProjectRepository>>,
    provider: Arc<Provider>,
    /// How often the provider was asked to do something.
    asked: Arc<AtomicUsize>,
    /// How often the installed Claude Code was looked at.
    checks: Arc<AtomicUsize>,
}

impl App {
    async fn open(root: &Path) -> Self {
        let repo = SqliteProjectRepository::open(&root.join("devpulse.db"))
            .await
            .unwrap();
        let work = root.join("claude-runs");
        let slots = RunSlots::limited();
        let limits = SupervisorConfig {
            slots: slots.clone(),
            ..limits()
        };
        let adapter = ClaudeAdapter::new(config(&repo, &work));
        let (provider, reports) = SupervisedProvider::with_adapter(adapter, limits);
        let provider = Arc::new(provider);
        let (asked, checks) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let counted: Box<dyn SessionProvider> = Box::new(Counted {
            provider: provider.clone(),
            asked: asked.clone(),
        });
        let service = Arc::new(SessionService::awaiting_recovery(repo.clone(), counted));
        tokio::spawn(session_runtime::record_reports(
            Arc::downgrade(&service),
            reports,
            |_| {},
        ));
        let counter = checks.clone();
        let check = move || -> std::pin::Pin<Box<dyn Future<Output = ClaudeReadiness> + Send>> {
            counter.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { ReadinessState::NotSignedIn.into() })
        };
        let hub = SessionHub::new(
            repo.clone(),
            vec![service],
            true,
            Box::new(check),
            vec![slots],
        );
        Self {
            repo,
            work,
            hub: Arc::new(hub),
            provider,
            asked,
            checks,
        }
    }

    /// Opens Devpulse at this time.
    async fn started(root: &Path, now: DateTime<Utc>) -> Self {
        let app = Self::open(root).await;
        app.hub.start(now).await.unwrap();
        app
    }

    async fn session(&self, project: Uuid, id: Uuid) -> CodingSession {
        self.repo.snapshot(project, id).await.unwrap().session
    }

    async fn settled(&self, project: Uuid, id: Uuid) -> CodingSession {
        eventually("the run to end", || async {
            let session = self.session(project, id).await;
            session.state.is_settled().then_some(session)
        })
        .await
    }

    async fn send(
        &self,
        project: Uuid,
        target: Target,
        kind: CommandKind,
    ) -> Result<CodingSession, SessionError> {
        self.hub
            .execute(project, target, Uuid::new_v4(), kind, || {})
            .await
    }

    async fn start(&self, project: &support::Project, prompt: &str) -> CodingSession {
        let target = Target::New {
            provider: SessionProviderKind::Claude,
            task_id: project.task,
        };
        let prompt = prompt.into();
        let started = self.send(project.id, target, CommandKind::Start { prompt });
        started.await.unwrap()
    }

    async fn ids(&self, project: Uuid) -> Vec<Uuid> {
        let sessions = self.repo.list_sessions(project, None).await.unwrap();
        sessions.into_iter().map(|session| session.id).collect()
    }
}

/// Every stored event of a session, complete.
async fn events(repo: &SqliteProjectRepository, project: Uuid, id: Uuid) -> Vec<SessionEvent> {
    let mut cursor = repo.snapshot(project, id).await.unwrap().cursor;
    cursor.after_seq = "0".into();
    let page = repo.page(project, cursor, 100).await.unwrap();
    assert!(!page.has_more);
    page.events
}

/// Another process that runs Devpulse and one session for each prompt.
struct Host {
    process: tokio::process::Child,
    root: PathBuf,
    project: Uuid,
    task: Uuid,
    /// In the order of the prompts.
    sessions: Vec<Uuid>,
    _temp: tempfile::TempDir,
}

/// Not a test of its own: the process that [`Host::crash`] kills.
#[tokio::test]
#[ignore = "started by Host::running"]
async fn host() {
    let prompts = std::env::var(PROMPTS).unwrap();
    let world = World::new().await;
    println!();
    println!("PROJECT {}", world.projects[0].id);
    println!("TASK {}", world.projects[0].task);
    for prompt in prompts.split('|') {
        let started = world.start(prompt).await;
        println!("SESSION {}", started.id);
        match prompt {
            "silent" => {
                eventually("the conversation to start", || async {
                    let session = world.session(&started).await;
                    session.conversation_started.then_some(())
                })
                .await;
            }
            "edit" => drop(world.asked(&started).await),
            _ => drop(world.settled(&started).await),
        }
    }
    println!("ROOT {}", world.work.parent().unwrap().display());
    std::future::pending::<()>().await;
}

impl Host {
    async fn running(prompts: &[&str]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let mut process = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "host", "--nocapture"])
            .env(PROMPTS, prompts.join("|"))
            .env("TEMP", temp.path())
            .env("TMP", temp.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(process.stdout.take().unwrap()).lines();
        let (mut ids, mut sessions) = (vec![], vec![]);
        let root = timeout(LONG, async {
            loop {
                let line = lines.next_line().await.unwrap().expect("host ended early");
                match line.split_once(' ') {
                    Some(("PROJECT" | "TASK", id)) => ids.push(id.parse().unwrap()),
                    Some(("SESSION", id)) => sessions.push(id.parse().unwrap()),
                    Some(("ROOT", root)) => return PathBuf::from(root),
                    _ => {}
                }
            }
        });
        let root = root.await.unwrap();
        Self {
            process,
            root,
            project: ids[0],
            task: ids[1],
            sessions,
            _temp: temp,
        }
    }

    async fn crash(&mut self) {
        self.process.kill().await.unwrap();
        self.assert_no_process().await;
    }

    /// Windows refuses to rename a folder while any process works in it.
    async fn assert_no_process(&self) {
        let folder = self.root.join("project 0");
        let probe = folder.with_extension("probe");
        eventually("every process to end", || async {
            fs::rename(&folder, &probe).ok()
        })
        .await;
        fs::rename(&probe, &folder).unwrap();
    }

    fn file(&self) -> String {
        fs::read_to_string(self.root.join("project 0").join("example.txt")).unwrap()
    }
}

// A restart

#[tokio::test]
async fn a_restart_marks_a_live_run_interrupted_and_unknown() {
    let mut host = Host::running(&["silent"]).await;
    host.crash().await;
    let app = App::open(&host.root).await;
    let before = app.session(host.project, host.sessions[0]).await;
    assert_eq!(before.state, SessionState::Running);
    app.hub.start(Utc::now()).await.unwrap();
    let after = app.session(host.project, host.sessions[0]).await;
    assert_eq!(ending(&after), UNKNOWN);
    assert!(app.hub.may_quit().await);
}

#[tokio::test]
async fn a_restart_starts_no_process() {
    let mut host = Host::running(&["hello", "silent"]).await;
    host.crash().await;
    let app = App::started(&host.root, Utc::now()).await;
    app.hub.approvals().await.unwrap();
    // Something started late would show by then.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(app.asked.load(Ordering::SeqCst), 0);
    assert_eq!(app.checks.load(Ordering::SeqCst), 0);
    assert_eq!(app.provider.processes().unwrap(), 0);
    assert_eq!(run_folders(&app.work), 0);
    host.assert_no_process().await;
}

#[tokio::test]
async fn resuming_after_a_restart_keeps_the_id_and_sends_only_the_new_prompt() {
    let mut host = Host::running(&["silent"]).await;
    host.crash().await;
    let app = App::started(&host.root, Utc::now()).await;
    let (project, id) = (host.project, host.sessions[0]);
    let before = app.session(project, id).await;
    let prompt = "repeat only this";
    let resume = CommandKind::Resume {
        prompt: prompt.into(),
    };
    app.send(project, Target::Session(id), resume)
        .await
        .unwrap();
    let after = app.settled(project, id).await;
    assert_eq!(ending(&after), SUCCEEDED);
    assert_eq!(after.external_id, before.external_id);
    assert_ne!(after.run_id, before.run_id);
    let said: Vec<String> = events(&app.repo, project, id)
        .await
        .into_iter()
        .filter_map(|event| match event.payload {
            SessionEventPayload::OutputAdded { text } => Some(text),
            _ => None,
        })
        .collect();
    let flag = format!("--resume {}", before.external_id.unwrap());
    // The program says what it got: how it was called, and everything on its input.
    assert_eq!(said, [flag.as_str(), prompt]);
    assert_eq!(app.asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn history_is_identical_after_a_restart() {
    let mut host = Host::running(&["hello", "silent"]).await;
    let project = host.project;
    let [ended, live] = host.sessions[..] else {
        panic!("two sessions")
    };
    let read = async |repo: &SqliteProjectRepository| {
        let snapshot = repo.snapshot(project, ended).await.unwrap();
        let mut prompts = vec![];
        for id in [ended, live] {
            prompts.push(repo.prompts(project, id, None, 100).await.unwrap());
        }
        let titles = repo.titles(project).await.unwrap();
        let events = events(repo, project, ended).await;
        (snapshot.session, prompts, titles, events)
    };
    let open = App::open(&host.root).await;
    let before = read(&open.repo).await;
    let live_before = events(&open.repo, project, live).await;
    drop(open);
    host.crash().await;

    let app = App::started(&host.root, Utc::now()).await;

    assert!(!before.3.is_empty());
    assert_eq!(read(&app.repo).await, before);
    // A run that was cut off gets one more event, which says so.
    let mut live_after = events(&app.repo, project, live).await;
    let added = live_after.split_off(live_before.len());
    assert_eq!(live_after, live_before);
    let added: Vec<_> = added.into_iter().map(|event| event.payload).collect();
    let (state, outcome) = UNKNOWN;
    assert_eq!(
        added,
        [SessionEventPayload::StateChanged { state, outcome }]
    );
}

#[tokio::test]
async fn a_pending_request_from_before_a_restart_cannot_be_approved() {
    let mut host = Host::running(&["edit"]).await;
    let app = App::open(&host.root).await;
    let waiting = app.repo.list_approvals().await.unwrap();
    let [waiting] = &waiting[..] else {
        panic!("one request")
    };
    assert!(waiting.detail.is_some());
    host.crash().await;
    app.hub.start(Utc::now()).await.unwrap();

    assert_eq!(app.hub.approvals().await, Ok(vec![]));
    for decision in [Decision::Once, Decision::Reject] {
        let (session, id, revision) = (waiting.session_id, waiting.id, waiting.revision);
        let key = Uuid::new_v4();
        let answer = app
            .hub
            .reply(host.project, session, id, revision, key, decision, || {});
        assert_eq!(answer.await, Err(SessionError::Conflict));
    }
    let snapshot = app.repo.snapshot(host.project, waiting.session_id).await;
    let [closed] = &snapshot.unwrap().approvals[..] else {
        panic!("one request")
    };
    assert_eq!(closed.state, ApprovalState::Unavailable);
    assert_eq!(closed.detail, None);
    assert_eq!(app.asked.load(Ordering::SeqCst), 0);
    assert_eq!(host.file(), ORIGINAL);
}

// Retention

/// A session of the simulation that has ended.
async fn simulated(repo: &SqliteProjectRepository, project: Uuid, task: Uuid) -> Uuid {
    let stored = repo.project(project).await.unwrap().unwrap();
    let root = stored.root_path.to_str().unwrap().into();
    let provider = SessionProviderKind::Simulation;
    repo.set_grant(project, provider, true, root, 0)
        .await
        .unwrap();
    let service = SessionService::new(repo.clone(), FakeSessionProvider::new());
    let start = CommandKind::Start {
        prompt: "Explain".into(),
    };
    let key = Uuid::new_v4();
    let started = service.execute(project, Some(task), None, key, start, now());
    let id = started.await.unwrap().id;
    let key = Uuid::new_v4();
    let stopped = service.execute(project, None, Some(id), key, CommandKind::Stop, now());
    assert!(stopped.await.unwrap().state.is_settled());
    id
}

#[tokio::test]
async fn sessions_older_than_30_days_are_removed_at_startup() {
    let mut host = Host::running(&["hello", "silent"]).await;
    host.crash().await;
    let (project, now) = (host.project, Utc::now());
    let [ended, cut_off] = host.sessions[..] else {
        panic!("two sessions")
    };
    let sorted = |mut ids: Vec<Uuid>| {
        ids.sort();
        ids
    };
    let app = App::open(&host.root).await;
    let simulated = simulated(&app.repo, project, host.task).await;
    drop(app);

    for (days, left) in [
        (29, vec![ended, cut_off, simulated]),
        // The run that was cut off was found and ended on day 29, which counts as activity.
        (31, vec![cut_off, simulated]),
        (58, vec![cut_off, simulated]),
        (60, vec![simulated]),
    ] {
        let app = App::started(&host.root, now + TimeDelta::days(days)).await;
        assert_eq!(sorted(app.ids(project).await), sorted(left), "day {days}");
    }
}

#[tokio::test]
async fn an_app_that_stays_open_removes_expired_sessions_but_no_live_run() {
    let world = World::new().await;
    let project = &world.projects[0];
    let root = world.work.parent().unwrap();
    let began = Utc::now();
    let app = App::started(root, began).await;
    let ended = app.start(project, "hello").await.id;
    app.settled(project.id, ended).await;
    let live = app.start(project, "silent").await.id;

    let clock = Arc::new(Mutex::new(began));
    let removals = Arc::new(AtomicUsize::new(0));
    let (hub, time, told) = (app.hub.clone(), clock.clone(), removals.clone());
    let checking = tokio::spawn(async move {
        let clock = || *time.lock().unwrap();
        let removed = || {
            told.fetch_add(1, Ordering::SeqCst);
        };
        hub.keep_removing_expired(Duration::from_millis(10), clock, removed)
            .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(app.ids(project.id).await.len(), 2);
    assert_eq!(removals.load(Ordering::SeqCst), 0);

    *clock.lock().unwrap() = began + TimeDelta::days(31);
    eventually("the old session to be removed", || async {
        (app.ids(project.id).await == [live]).then_some(())
    })
    .await;
    // Told once, although the checks go on.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(removals.load(Ordering::SeqCst), 1);
    let running = app.session(project.id, live).await;
    assert_eq!(running.state, SessionState::Running);

    let stop = app.send(project.id, Target::Session(live), CommandKind::Stop);
    // It can already be removed when the stop reads it back.
    assert!(matches!(stop.await, Ok(_) | Err(SessionError::NotFound)));
    eventually("the stopped session to be removed", || async {
        app.ids(project.id).await.is_empty().then_some(())
    })
    .await;
    checking.abort();
}

/// The tests above call what the app calls. This checks that it does.
#[test]
fn the_app_recovers_and_expires_sessions_and_refuses_to_quit() {
    let runtime = include_str!("../src/runtime.rs").replace("\r\n", "\n");
    let (_, new) = runtime
        .split_once("pub(crate) async fn new(")
        .expect("AppState::new");
    let (new, _) = new.split_once("\n    }\n").unwrap();
    assert!(new.contains("sessions.start(chrono::Utc::now())"));
    let (_, scheduler) = runtime
        .split_once("pub(crate) fn start_scheduler(")
        .unwrap();
    let (scheduler, _) = scheduler.split_once("\n}\n").unwrap();
    assert!(scheduler.contains("start_session_expiry("));
    assert!(runtime.contains(".keep_removing_expired("));

    let tray = include_str!("../src/tray.rs");
    assert!(tray.contains("may_quit()"));
    assert!(tray.contains("\"Stop active sessions before quitting.\""));
    assert!(!tray.contains("simulated"));
}

// Deletion

#[tokio::test]
async fn deleting_again_finds_nothing_and_touches_no_other_session() {
    let world = World::new().await;
    let project = &world.projects[0];
    let app = App::started(world.work.parent().unwrap(), Utc::now()).await;
    let first = app.start(project, "hello").await.id;
    app.settled(project.id, first).await;
    let second = app.start(project, "hello").await.id;
    app.settled(project.id, second).await;

    assert_eq!(app.hub.delete(project.id, first).await, Ok(()));
    // The window takes this for success, because the session is gone.
    let again = app.hub.delete(project.id, first).await;
    assert_eq!(again, Err(SessionError::NotFound));
    assert_eq!(app.ids(project.id).await, [second]);
    assert_eq!(app.asked.load(Ordering::SeqCst), 2);
}

// Run folders

#[tokio::test]
async fn a_crash_leaves_a_run_folder_that_only_a_later_start_removes() {
    let mut host = Host::running(&["silent"]).await;
    let work = host.root.join("claude-runs");
    // Another Devpulse, while the run is live.
    drop(App::started(&host.root, Utc::now()).await);
    assert_eq!(run_folders(&work), 1);
    host.crash().await;
    assert_eq!(run_folders(&work), 1);
    let app = App::open(&host.root).await;
    assert_eq!(run_folders(&app.work), 0);
}

async fn session_to_launch(world: &World) -> CodingSession {
    let provider = SessionProviderKind::Claude;
    let grant = world.repo.grant(world.projects[0].id, provider).await;
    let grant = grant.unwrap().unwrap();
    CodingSession {
        id: Uuid::new_v4(),
        project_id: grant.project_id,
        run_id: Uuid::new_v4(),
        provider,
        external_id: Some(Uuid::new_v4().to_string()),
        root: grant.root,
        grant_generation: grant.generation,
        revision: 1,
        state: SessionState::Starting,
        outcome: RunOutcome::None,
        conversation_started: false,
    }
}

/// A start that is cancelled while it is prepared removes its own folder, but Devpulse can end
/// before that succeeds.
#[test]
fn a_folder_whose_removal_was_cut_short_is_removed_at_the_next_start() {
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (world, folder, held) = runtime.block_on(async {
        let world = World::new().await;
        let adapter = ClaudeAdapter::new(config(&world.repo, &world.work));
        let session = session_to_launch(&world).await;
        let spec = adapter.launch(&session, "hello", PIPE).await;
        drop(spec.unwrap_or_else(|refusal| panic!("{}", refusal.reason)));
        let folder = world.run_folder(&session);
        // As Windows can do for a moment.
        let held = File::options()
            .read(true)
            .share_mode(3)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&folder)
            .unwrap();
        adapter.finished(&session);
        tokio::time::sleep(Duration::from_millis(20)).await;
        (world, folder, held)
    });
    drop(runtime);
    drop(held);
    assert!(folder.exists());

    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async { drop(ClaudeAdapter::new(config(&world.repo, &world.work))) });
    assert!(!folder.exists());
}

/// While the processes of a run are not confirmed gone, `finished` is not called.
#[tokio::test]
async fn the_folder_of_an_unconfirmed_run_stays_until_devpulse_ends() {
    let world = World::new().await;
    let devpulse = ClaudeAdapter::new(config(&world.repo, &world.work));
    let session = session_to_launch(&world).await;
    let spec = devpulse.launch(&session, "hello", PIPE).await;
    drop(spec.unwrap_or_else(|refusal| panic!("{}", refusal.reason)));
    let folder = world.run_folder(&session);

    drop(ClaudeAdapter::new(config(&world.repo, &world.work)));
    assert!(folder.join("mcp.json").exists() && folder.join("settings.json").exists());

    // Its processes end with it, because it holds their job.
    drop(devpulse);
    drop(ClaudeAdapter::new(config(&world.repo, &world.work)));
    assert!(!folder.exists());
}

// The log

/// Everything that this process logs, on every thread.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend(part);
        Ok(part.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).to_lowercase()
    }
}

#[tokio::test]
async fn logs_contain_no_prompt_output_path_or_account() {
    const PROMPT: &str = "zqprompt7f3a";
    const OUTPUT: &str = "zqoutput7f3a";
    const FOLDER: &str = "zqfolder7f3a";
    const EMAIL: &str = "zqperson7f3a@example.com";
    const ORGANIZATION: &str = "zqorganization7f3a";
    const PRIVATE: [&str; 5] = [PROMPT, OUTPUT, FOLDER, EMAIL, ORGANIZATION];

    let log = Log::default();
    let writer = log.clone();
    // As in the app, except that it also takes what the app leaves out.
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .try_init()
        .unwrap();
    // First that a leak would be found, from any thread.
    for text in PRIVATE {
        let elsewhere = tokio::task::spawn_blocking(move || tracing::info!("{text}"));
        elsewhere.await.unwrap();
        assert!(log.text().contains(text), "{text}");
    }
    log.0.lock().unwrap().clear();

    let mut world = World::new().await;
    let root = world.work.parent().unwrap().to_owned();
    let project = add_project(&world.repo, &root.join(FOLDER)).await;
    let private = format!("{OUTPUT} {EMAIL} {ORGANIZATION}");
    fs::write(project.folder.join("private.txt"), &private).unwrap();
    let app = App::started(&root, Utc::now()).await;

    // Runs that succeed and that fail in different ways, each with an edit that is approved.
    for (how, end) in [
        ("succeeds", SUCCEEDED),
        ("fails", IDLE_FAILED),
        ("crashes", UNKNOWN),
        ("garbles", UNKNOWN),
    ] {
        fs::write(project.folder.join("example.txt"), ORIGINAL).unwrap();
        let session = app
            .start(&project, &format!("private {how} {PROMPT}"))
            .await;
        let asked = eventually("a request", || async {
            app.hub.approvals().await.unwrap().pop()
        })
        .await;
        let (id, revision, key) = (asked.id, asked.revision, Uuid::new_v4());
        let answer = app.hub.reply(
            project.id,
            session.id,
            id,
            revision,
            key,
            Decision::Once,
            || {},
        );
        assert_eq!(answer.await, Ok(ReplyOutcome::Applied));
        let ended = app.settled(project.id, session.id).await;
        assert_eq!(ending(&ended), end, "{how}");
        let history = format!("{:?}", events(&app.repo, project.id, session.id).await);
        assert!(history.contains(OUTPUT), "{how}: nothing private was read");
    }
    // One that reports an account where Devpulse expects none.
    let session = app.start(&project, "bad_init account").await;
    app.settled(project.id, session.id).await;
    // One that another run keeps from starting, and one that is stopped.
    let live = app.start(&project, "silent").await;
    app.start(&project, &format!("hello {PROMPT}")).await;
    let stop = app.send(project.id, Target::Session(live.id), CommandKind::Stop);
    stop.await.unwrap();
    // One whose folder is gone.
    let moved = project.folder.with_extension("moved");
    eventually("the folder to be free", || async {
        fs::rename(&project.folder, &moved).ok()
    })
    .await;
    let refused = app.start(&project, &format!("hello {PROMPT}")).await;
    assert_eq!(ending(&refused), IDLE_FAILED);
    fs::rename(&moved, &project.folder).unwrap();

    // The sign-in, which is the only place where Claude Code says whose account it is.
    let home = root.join("home");
    let programs = home.join(r".local\bin");
    fs::create_dir_all(&programs).unwrap();
    let program = programs.join("claude.exe");
    fs::copy(env!("CARGO_BIN_EXE_devpulse-fake-claude"), &program).unwrap();
    let mut env: Vec<_> = std::env::vars_os()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("USERPROFILE"))
        .filter(|(name, _)| !name.eq_ignore_ascii_case("CLAUDE_CONFIG_DIR"))
        .collect();
    env.push(("USERPROFILE".into(), home.into()));
    let lookup = Lookup {
        env,
        project_roots: vec![project.folder.clone()],
        folder: root.clone(),
    };
    for (method, state) in [
        ("claude.ai", ReadinessState::Ready),
        ("api_key", ReadinessState::UnsupportedSignIn),
        ("\"", ReadinessState::CheckFailed),
    ] {
        let account = format!(
            r#"{{"loggedIn":true,"authMethod":"{method}","apiProvider":"firstParty","email":"{EMAIL}","orgName":"{ORGANIZATION}"}}"#
        );
        fs::write(program.with_extension("auth"), account).unwrap();
        let readiness = Checks::stand_in(|_, _| true, LONG).readiness(&lookup).await;
        assert_eq!(readiness.state, state);
    }

    app.hub.delete(project.id, refused.id).await.unwrap();
    let later = Utc::now() + TimeDelta::days(31);
    drop(app);
    let app = App::started(&root, later).await;
    assert!(app.ids(project.id).await.is_empty());
    world.projects.push(project);

    let log = log.text();
    for expected in [
        "claude reported an unexpected setting field=\"apikeysource\"",
        "claude session ended by devpulse",
        "devpulse cannot vouch for how a claude session ended",
        "too many live runs",
        "the project folder was moved",
    ] {
        assert!(log.contains(expected), "not logged: {expected}");
    }
    for text in PRIVATE {
        let line = log.lines().find(|line| line.contains(text));
        assert_eq!(line, None, "{text}");
    }
}
