//! The Claude adapter end to end: a fake CLI, the real approval helper, a real pipe and a real
//! database. The real Claude Code is never started here. What the fake prints was recorded
//! from the real one by `scripts/claude-conformance`.
#![cfg(windows)]
#[path = "../src/session_runtime.rs"]
#[allow(dead_code)]
mod session_runtime;

use devpulse_adapters::SqliteProjectRepository;
use devpulse_core::*;
use devpulse_desktop::{
    approval_ipc::ApprovalRequest,
    claude_provider::{
        ClaudeAdapter, ClaudeConfig, CliSource, LaunchLimits, StoredProjects, remove_leftovers,
    },
    run_supervisor::{
        LaunchSpec, Refusal, RunAdapter, RunDraft, RunFacts, SupervisedProvider, SupervisorConfig,
    },
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs::{self, File},
    future::Future,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};
use uuid::Uuid;

const LONG: Duration = Duration::from_secs(60);
const UNEXPECTED: &str = "Claude started with settings Devpulse did not expect.";
const EARLY: &str =
    "Claude reported a result before it reported how it started, so its outcome is unknown.";
const HELPER_LOST: &str = "The approval helper stopped during this run, so its outcome is unknown.";
const IDLE_FAILED: (SessionState, RunOutcome) = (SessionState::Idle, RunOutcome::Failed);
const DENIED: (SessionState, RunOutcome) = (SessionState::Idle, RunOutcome::Denied);
const SUCCEEDED: (SessionState, RunOutcome) = (SessionState::Idle, RunOutcome::Succeeded);
const UNKNOWN: (SessionState, RunOutcome) = (SessionState::Interrupted, RunOutcome::Unknown);
const ORIGINAL: &str = "status: draft\n";
/// Valid on Windows, and awkward for command lines, JSON and shells.
const AWKWARD: &str = "Año nuevo 日本 'x' & (1) %PATH%";
const FORBIDDEN: [&str; 12] = [
    "--dangerously-skip-permissions",
    "--allow-dangerously-skip-permissions",
    "acceptEdits",
    "auto",
    "bypassPermissions",
    "--allowedTools",
    "--allowed-tools",
    "--allow-account-switch",
    "--input-format",
    "--safe-mode",
    "--add-dir",
    "stdio",
];

type Provider = SupervisedProvider<ClaudeAdapter>;

struct Project {
    id: Uuid,
    task: Uuid,
    /// Without the `\\?\` prefix.
    folder: PathBuf,
}

struct World {
    repo: SqliteProjectRepository,
    work: PathBuf,
    projects: Vec<Project>,
    service: Arc<SessionService<SqliteProjectRepository, Provider>>,
    /// Dropped last, once nothing uses it.
    dir: tempfile::TempDir,
}

fn limits() -> SupervisorConfig {
    SupervisorConfig {
        approval_deadline: LONG,
        exit_limit: Duration::from_secs(10),
        start_limit: LONG,
        stall_limit: LONG,
        drafts: None,
    }
}

fn plain(path: &Path) -> PathBuf {
    path.to_str().unwrap().trim_start_matches(r"\\?\").into()
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn config(repo: &SqliteProjectRepository, work: &Path) -> ClaudeConfig {
    ClaudeConfig {
        cli: CliSource::Test(env!("CARGO_BIN_EXE_devpulse-fake-claude").into()),
        helper: env!("CARGO_BIN_EXE_devpulse-approvals").into(),
        work: work.into(),
        stored: Arc::new(repo.clone()),
        limits: LaunchLimits::default(),
    }
}

impl World {
    async fn new() -> Self {
        Self::with(1, limits(), |_| {}).await
    }

    async fn with(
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

    async fn try_start(&self, project: usize, prompt: &str) -> Result<CodingSession, SessionError> {
        let Project { id, task, .. } = self.projects[project];
        let start = CommandKind::Start {
            prompt: prompt.into(),
        };
        self.service
            .execute(id, Some(task), None, Uuid::new_v4(), start, now())
            .await
    }

    async fn start(&self, prompt: &str) -> CodingSession {
        self.try_start(0, prompt).await.unwrap()
    }

    async fn send(&self, session: &CodingSession, kind: CommandKind) -> CodingSession {
        let (project, id) = (session.project_id, Some(session.id));
        self.service
            .execute(project, None, id, Uuid::new_v4(), kind, now())
            .await
            .unwrap()
    }

    async fn resume(&self, session: &CodingSession, prompt: &str) -> CodingSession {
        let prompt = prompt.into();
        self.send(session, CommandKind::Resume { prompt }).await
    }

    async fn stop(&self, session: &CodingSession) -> CodingSession {
        self.send(session, CommandKind::Stop).await
    }

    async fn session(&self, session: &CodingSession) -> CodingSession {
        let snapshot = self.repo.snapshot(session.project_id, session.id).await;
        snapshot.unwrap().session
    }

    async fn settled(&self, session: &CodingSession) -> CodingSession {
        eventually("the run to end", || async {
            let session = self.session(session).await;
            session.state.is_settled().then_some(session)
        })
        .await
    }

    /// Everything stored about the session, except what commands did.
    async fn history(&self, session: &CodingSession) -> Vec<SessionEventPayload> {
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

    async fn output(&self, session: &CodingSession) -> Vec<String> {
        let history = self.history(session).await.into_iter();
        history
            .filter_map(|payload| match payload {
                SessionEventPayload::OutputAdded { text } => Some(text),
                _ => None,
            })
            .collect()
    }

    async fn errors(&self, session: &CodingSession) -> Vec<String> {
        let history = self.history(session).await.into_iter();
        history
            .filter_map(|payload| match payload {
                SessionEventPayload::ErrorReported { message } => Some(message),
                _ => None,
            })
            .collect()
    }

    fn file(&self) -> String {
        fs::read_to_string(self.projects[0].folder.join("example.txt")).unwrap()
    }

    fn run_folder(&self, session: &CodingSession) -> PathBuf {
        self.work.join(session.run_id.to_string())
    }

    /// Runs one prompt until it ends, and checks that it left nothing behind.
    async fn run(&self, prompt: &str) -> CodingSession {
        let started = self.start(prompt).await;
        let ended = self.settled(&started).await;
        self.assert_nothing_left().await;
        ended
    }

    async fn assert_nothing_left(&self) {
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

fn run_folders(work: &Path) -> usize {
    fs::read_dir(work).map_or(0, Iterator::count)
}

fn connect(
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

async fn add_project(repo: &SqliteProjectRepository, folder: &Path) -> Project {
    fs::create_dir(folder).unwrap();
    fs::write(folder.join("example.txt"), ORIGINAL).unwrap();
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

async fn allow(repo: &SqliteProjectRepository, id: Uuid, root: &Path) -> Option<SessionGrant> {
    let root = root.to_str().unwrap().into();
    let provider = SessionProviderKind::Claude;
    repo.set_grant(id, provider, true, root, CLAUDE_DISCLOSURE_VERSION)
        .await
        .unwrap()
}

async fn eventually<T, F: Future<Output = Option<T>>>(what: &str, check: impl Fn() -> F) -> T {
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

fn ending(session: &CodingSession) -> (SessionState, RunOutcome) {
    (session.state.clone(), session.outcome.clone())
}

// What is launched

/// A session of the first project, as the service would pass it on.
async fn stored_session(world: &World, conversation_started: bool) -> CodingSession {
    let project = &world.projects[0];
    let provider = SessionProviderKind::Claude;
    let grant = world.repo.grant(project.id, provider).await;
    let grant = grant.unwrap().unwrap();
    CodingSession {
        id: Uuid::new_v4(),
        project_id: project.id,
        run_id: Uuid::new_v4(),
        provider,
        external_id: Some(Uuid::new_v4().to_string()),
        root: grant.root,
        grant_generation: grant.generation,
        revision: 1,
        state: SessionState::Starting,
        outcome: RunOutcome::None,
        conversation_started,
    }
}

fn adapter(world: &World) -> ClaudeAdapter {
    ClaudeAdapter::new(config(&world.repo, &world.work))
}

const PIPE: &str = r"\\.\pipe\devpulse-approval-00000000-0000-4000-8000-000000000001";

async fn prepared(adapter: &ClaudeAdapter, session: &CodingSession) -> LaunchSpec {
    let spec = adapter.launch(session, "SECRET PROMPT", PIPE).await;
    spec.unwrap_or_else(|refusal| panic!("{}", refusal.reason))
}

fn refused(result: Result<LaunchSpec, Refusal>) -> String {
    let refusal = result.err().expect("the start is refused");
    let reason = refusal.reason;
    refusal
        .text
        .unwrap_or_else(|| panic!("the user is not told: {reason}"))
}

/// `PROFILE` in the conformance suite, which is what was checked with the real CLI.
fn verified_profile() -> Vec<String> {
    let suite = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/claude-conformance/run.mjs");
    let suite = fs::read_to_string(suite).unwrap();
    let (_, profile) = suite
        .split_once("export const PROFILE = Object.freeze([")
        .unwrap();
    let (profile, _) = profile.split_once("]);").unwrap();
    let quoted = profile.split('\'').skip(1).step_by(2);
    quoted.map(Into::into).collect()
}

#[tokio::test]
async fn arguments_match_the_verified_profile() {
    let world = World::new().await;
    let adapter = adapter(&world);
    let session = stored_session(&world, false).await;
    let folder = world.run_folder(&session);

    let spec = prepared(&adapter, &session).await;

    let args: Vec<String> = spec
        .args
        .iter()
        .map(|arg| arg.to_str().unwrap().into())
        .collect();
    let settings = folder.join("settings.json");
    let mcp = folder.join("mcp.json");
    let expected = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--session-id",
        session.external_id.as_ref().unwrap(),
        "--restricted",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--no-chrome",
        "--permission-mode",
        "manual",
        "--tools",
        "Read,Glob,Grep,Edit,Write",
        "--disallowedTools",
        "mcp__*",
        "--settings",
        settings.to_str().unwrap(),
        "--mcp-config",
        mcp.to_str().unwrap(),
        "--permission-prompt-tool",
        "mcp__devpulse_approvals__decide",
        "--max-budget-usd",
        "5.00",
    ];
    assert_eq!(args, expected);
    let profile = verified_profile();
    assert_eq!(args.len(), profile.len());
    for (arg, verified) in args.iter().zip(&profile) {
        assert!(verified.starts_with('<') || arg == verified, "{arg}");
    }
    assert!(folder.is_absolute());
    assert_eq!(spec.cwd, world.projects[0].folder);
    assert_eq!(
        spec.program.canonicalize().unwrap(),
        Path::new(env!("CARGO_BIN_EXE_devpulse-fake-claude"))
            .canonicalize()
            .unwrap()
    );
    adapter.finished(&session);
}

#[tokio::test]
async fn forbidden_flags_are_never_present() {
    let world = World::new().await;
    let adapter = adapter(&world);
    for conversation_started in [false, true] {
        let session = stored_session(&world, conversation_started).await;
        let spec = prepared(&adapter, &session).await;
        for arg in &spec.args {
            let arg = arg.to_str().unwrap();
            assert!(!FORBIDDEN.contains(&arg), "{arg}");
            assert!(!arg.contains("updatedPermissions"), "{arg}");
        }
        let settings = fs::read(world.run_folder(&session).join("settings.json")).unwrap();
        let settings: Value = serde_json::from_slice(&settings).unwrap();
        // Only deny rules: nothing is ever allowed in advance.
        let rules: Vec<&String> = settings.as_object().unwrap().keys().collect();
        assert_eq!(rules, ["permissions"]);
        let rules = settings["permissions"].as_object().unwrap();
        assert_eq!(rules.keys().collect::<Vec<_>>(), ["deny"]);
        for (name, _) in &spec.env {
            let name = name.to_str().unwrap().to_uppercase();
            assert!(
                !name.contains("KEY") || name == "GIT_CONFIG_KEY_0",
                "{name}"
            );
            assert!(!name.contains("TOKEN"), "{name}");
        }
        adapter.finished(&session);
    }
}

#[tokio::test]
async fn the_prompt_is_not_in_the_arguments() {
    let world = World::new().await;
    let adapter = adapter(&world);
    let session = stored_session(&world, false).await;
    let spec = prepared(&adapter, &session).await;
    assert_eq!(spec.stdin, b"SECRET PROMPT");
    let environment = spec.env.iter().flat_map(|(name, value)| [name, value]);
    let seen_by_others: Vec<&OsString> = spec.args.iter().chain(environment).collect();
    for text in seen_by_others {
        assert!(!text.to_string_lossy().contains("SECRET"), "{text:?}");
    }
    for file in ["mcp.json", "settings.json"] {
        let file = fs::read_to_string(world.run_folder(&session).join(file)).unwrap();
        assert!(!file.contains("SECRET"));
    }
    adapter.finished(&session);
}

#[tokio::test]
async fn the_run_folder_names_only_the_helper_the_pipe_and_the_run() {
    let world = World::new().await;
    let adapter = adapter(&world);
    let session = stored_session(&world, false).await;
    let spec = prepared(&adapter, &session).await;
    let folder = world.run_folder(&session);
    let read = |name: &str| -> Value {
        serde_json::from_slice(&fs::read(folder.join(name)).unwrap()).unwrap()
    };

    let env = json!({"DEVPULSE_APPROVAL_PIPE": PIPE, "DEVPULSE_APPROVAL_RUN": session.run_id});
    let helper = json!({"command": env!("CARGO_BIN_EXE_devpulse-approvals"), "args": [],
        "env": env});
    assert_eq!(
        read("mcp.json"),
        json!({"mcpServers": {"devpulse_approvals": helper}})
    );
    let deny: Vec<String> = [
        "**/.env",
        "**/.env.*",
        "**/*.pem",
        "**/*.key",
        "**/*.pfx",
        "**/id_rsa*",
        "**/id_ed25519*",
        "**/.npmrc",
        "**/.netrc",
        "**/*.tfstate",
        "**/*.tfvars",
        "**/credentials*.json",
    ]
    .map(|pattern| format!("Read({pattern})"))
    .into();
    assert_eq!(
        read("settings.json"),
        json!({"permissions": {"deny": deny}})
    );
    // While the run lives, nobody can change what it was given.
    drop(spec);
    for name in ["mcp.json", "settings.json"] {
        assert!(fs::write(folder.join(name), "{}").is_err());
        assert!(fs::remove_file(folder.join(name)).is_err());
    }
    adapter.finished(&session);
    eventually("the folder to be removed", || async {
        (!folder.exists()).then_some(())
    })
    .await;
}

/// The rules that the adapter writes are the rules that the suite checks with the real CLI.
#[tokio::test]
async fn deny_rules_match_the_conformance_suite() {
    let world = World::new().await;
    let adapter = adapter(&world);
    let session = stored_session(&world, false).await;
    let _spec = prepared(&adapter, &session).await;
    let settings = fs::read(world.run_folder(&session).join("settings.json")).unwrap();
    let settings: Value = serde_json::from_slice(&settings).unwrap();
    let suite = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/claude-conformance/run.mjs");
    let suite = fs::read_to_string(suite).unwrap();
    let (_, rules) = suite.split_once("const DENY_RULES = [").unwrap();
    let (rules, _) = rules.split_once("];").unwrap();
    let rules: Vec<&str> = rules.split('\'').skip(1).step_by(2).collect();
    assert_eq!(settings["permissions"]["deny"], json!(rules));
    adapter.finished(&session);
}

#[tokio::test]
async fn the_checked_program_and_the_folder_are_held_until_the_process_exists() {
    let world = World::new().await;
    // A copy, because Windows also protects a program that another test is running.
    let program = world.dir.path().join("claude.exe");
    fs::copy(env!("CARGO_BIN_EXE_devpulse-fake-claude"), &program).unwrap();
    let mut config = config(&world.repo, &world.work);
    config.cli = CliSource::Test(program);
    let adapter = ClaudeAdapter::new(config);
    let session = stored_session(&world, false).await;
    let spec = prepared(&adapter, &session).await;
    let change = |path: &Path| File::options().write(true).open(path).map(drop);
    let folder = &world.projects[0].folder;
    let moved = folder.with_extension("moved");

    assert!(change(&spec.program).is_err());
    assert!(fs::rename(folder, &moved).is_err());

    drop(spec.held);
    // Windows can hold it for a moment after the version check.
    eventually("the program to be released", || async {
        change(&spec.program).ok()
    })
    .await;
    fs::rename(folder, &moved).unwrap();
    adapter.finished(&session);
}

#[tokio::test]
async fn the_first_run_creates_and_later_runs_resume() {
    let world = World::new().await;
    let adapter = adapter(&world);
    for (conversation_started, flag, other) in [
        (false, "--session-id", "--resume"),
        (true, "--resume", "--session-id"),
    ] {
        let session = stored_session(&world, conversation_started).await;
        let spec = prepared(&adapter, &session).await;
        let position = spec.args.iter().position(|arg| arg == flag).unwrap();
        let id = session.external_id.as_ref().unwrap();
        assert_eq!(&spec.args[position + 1], id.as_str());
        assert!(!spec.args.iter().any(|arg| arg == other));
        adapter.finished(&session);
    }

    // Continuing a session whose first run never got a conversation creates it.
    let ended = world.run("crash_early").await;
    assert_eq!(ending(&ended), UNKNOWN);
    assert!(!ended.conversation_started);
    world.resume(&ended, "flags").await;
    let ended = world.settled(&ended).await;
    assert!(ended.conversation_started);
    world.resume(&ended, "flags").await;
    let ended = world.settled(&ended).await;
    let id = ended.external_id.clone().unwrap();
    assert_eq!(
        world.output(&ended).await,
        [format!("--session-id {id}"), format!("--resume {id}")]
    );
}

#[tokio::test]
async fn a_conversation_that_already_exists_is_resumed_next() {
    let world = World::new().await;
    let ended = world.run("already_in_use").await;
    assert_eq!(ending(&ended), IDLE_FAILED);
    assert!(ended.conversation_started);
    world.resume(&ended, "flags").await;
    let ended = world.settled(&ended).await;
    assert_eq!(ending(&ended), SUCCEEDED);
    let id = ended.external_id.clone().unwrap();
    assert_eq!(world.output(&ended).await, [format!("--resume {id}")]);

    // Only this exact text about this conversation counts.
    for prompt in ["already_in_use other", "already_in_use said"] {
        let ended = world.run(prompt).await;
        assert!(!ended.conversation_started, "{prompt}");
        assert_eq!(ending(&ended), UNKNOWN);
    }
}

// What the run reports about itself

async fn assert_rejected(prompt: &str) {
    let world = World::new().await;
    let ended = world.run(prompt).await;
    // The prompt was already sent, so what happened is not certain.
    assert_eq!(ending(&ended), UNKNOWN, "{prompt}");
    assert_eq!(world.errors(&ended).await, [UNEXPECTED], "{prompt}");
    assert!(world.output(&ended).await.is_empty(), "{prompt}");
    assert!(!ended.conversation_started, "{prompt}");
    assert_eq!(world.file(), ORIGINAL);
}

#[tokio::test]
async fn a_run_that_reports_unexpected_tools_is_ended() {
    for change in ["extra_tool", "missing_tool", "no_tools"] {
        assert_rejected(&format!("bad_init {change}")).await;
    }
}

#[tokio::test]
async fn a_run_that_reports_an_extra_mcp_server_is_ended() {
    for change in ["extra_server", "failed_server", "no_server"] {
        assert_rejected(&format!("bad_init {change}")).await;
    }
}

#[tokio::test]
async fn a_run_that_reports_another_permission_mode_is_ended() {
    assert_rejected("bad_init permission_mode").await;
}

#[tokio::test]
async fn a_run_that_reports_another_version_is_ended() {
    assert_rejected("bad_init version").await;
}

#[tokio::test]
async fn a_run_that_reports_another_folder_is_ended() {
    assert_rejected("bad_init folder").await;
    assert_rejected("bad_init additional_folder").await;
}

#[tokio::test]
async fn a_run_that_reports_another_conversation_is_ended() {
    assert_rejected("bad_init conversation").await;
}

#[tokio::test]
async fn a_run_that_reports_a_plugin_that_is_not_built_in_is_ended() {
    for change in ["plugin", "plugin_path", "no_plugins"] {
        assert_rejected(&format!("bad_init {change}")).await;
    }
}

#[tokio::test]
async fn a_run_that_reports_an_api_key_is_ended() {
    assert_rejected("bad_init api_key").await;
}

#[tokio::test]
async fn a_later_init_is_checked_like_the_first() {
    let world = World::new().await;
    // With a new message ID, and with the one of the first.
    for prompt in ["second_init api_key", "second_init same_id"] {
        let ended = world.run(prompt).await;
        assert_eq!(ending(&ended), UNKNOWN, "{prompt}");
        assert_eq!(world.errors(&ended).await, [UNEXPECTED]);
        assert_eq!(world.output(&ended).await, ["before"]);
    }
    let ended = world.run("second_init same").await;
    assert_eq!(ending(&ended), SUCCEEDED);
    assert_eq!(world.output(&ended).await, ["before", "after"]);
}

#[tokio::test]
async fn nothing_before_init_is_shown() {
    let (drafts, mut received) = mpsc::channel::<RunDraft>(100);
    let config = SupervisorConfig {
        drafts: Some(drafts),
        ..limits()
    };
    let world = World::with(1, config, |_| {}).await;
    let ended = world.run("activity_before_init").await;
    assert_eq!(ending(&ended), SUCCEEDED);
    assert_eq!(world.output(&ended).await, ["shown"]);
    let mut texts = vec![];
    while let Ok(draft) = received.try_recv() {
        texts.push(draft.text);
    }
    assert_eq!(texts, ["shown"]);

    // A run that claims success without ever saying how it started is not believed.
    let ended = world.run("result_without_init").await;
    assert_eq!(ending(&ended), UNKNOWN);
    assert!(!ended.conversation_started);
}

#[tokio::test]
async fn what_a_run_reports_before_init_keeps_its_outcome_unknown() {
    let world = World::new().await;
    for (prompt, error) in [
        ("early result", EARLY),
        ("early denial", EARLY),
        ("early failed_call", HELPER_LOST),
    ] {
        // A valid start, a successful result and exit code 0 follow.
        let ended = world.run(prompt).await;
        assert_eq!(ending(&ended), UNKNOWN, "{prompt}");
        assert_eq!(world.errors(&ended).await, [error], "{prompt}");
        assert_eq!(world.output(&ended).await, ["shown"]);
        assert!(ended.conversation_started);
    }
    let session = stored_session(&world, false).await;
    let mut facts = RunFacts::default();
    let denied = json!({"type": "result", "permission_denials": [{"tool_name": "Edit"}]});
    let shown = adapter(&world).message(&session, &mut facts, &denied);
    assert_eq!(shown, Ok(vec![]));
    assert!(facts.denied);
}

/// Only what asks for permission can fail to ask.
#[tokio::test]
async fn only_a_failed_change_means_that_the_helper_was_lost() {
    let world = World::new().await;
    let adapter = adapter(&world);
    let session = stored_session(&world, false).await;
    for (tool, lost) in [
        ("Edit", true),
        ("Write", true),
        ("Read", false),
        ("Grep", false),
    ] {
        let text = format!("<tool_use_error>Error calling tool ({tool}): failed</tool_use_error>");
        let block = json!({"type": "tool_result", "is_error": true, "content": text});
        let message = json!({"type": "user", "message": {"content": [block]}});
        let mut facts = RunFacts::default();
        adapter.message(&session, &mut facts, &message).unwrap();
        assert_eq!(facts.bridge_lost, lost, "{tool}");
    }
}

/// Collects what is logged on this thread.
#[derive(Clone, Default)]
struct Log(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend(part);
        Ok(part.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn the_log_names_the_unexpected_setting_but_not_its_value() {
    let world = World::new().await;
    let adapter = adapter(&world);
    let session = stored_session(&world, false).await;
    let _spec = prepared(&adapter, &session).await;
    let folder = world.projects[0].folder.to_str().unwrap();
    let init = json!({
        "type": "system", "subtype": "init", "cwd": folder,
        "session_id": session.external_id, "tools": ["Read", "Glob", "Grep", "Edit", "Write"],
        "mcp_servers": [{"name": "devpulse_approvals", "status": "connected"}],
        "permissionMode": "default", "apiKeySource": "none", "claude_code_version": "2.1.350",
        "plugins": [], "additional_directories": [],
    });
    let check = |init: &Value| adapter.message(&session, &mut RunFacts::default(), init);
    assert_eq!(
        check(&init),
        Ok(vec![SessionEventPayload::ConversationStarted])
    );
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .finish();
    let _logging = tracing::subscriber::set_default(subscriber);
    for field in [
        "cwd",
        "session_id",
        "tools",
        "mcp_servers",
        "permissionMode",
        "apiKeySource",
        "claude_code_version",
        "plugins",
        "additional_directories",
    ] {
        let mut wrong = init.clone();
        wrong[field] = json!(["PRIVATE"]);
        assert_eq!(check(&wrong), Err(UNEXPECTED.into()), "{field}");
        let logged = std::mem::take(&mut *log.0.lock().unwrap());
        let logged = String::from_utf8(logged).unwrap();
        assert!(logged.contains(field), "{field}: {logged}");
        assert!(!logged.contains("PRIVATE"), "{field}");
    }
    adapter.finished(&session);
}

#[tokio::test]
async fn replayed_messages_are_not_stored_again() {
    let world = World::new().await;
    let ended = world.run("replays_old_messages").await;
    assert_eq!(ending(&ended), SUCCEEDED);
    assert_eq!(world.output(&ended).await, ["old", "older", "new"]);
    let started =
        |payload: &SessionEventPayload| *payload == SessionEventPayload::ConversationStarted;
    let history = world.history(&ended).await;
    assert_eq!(history.into_iter().filter(started).count(), 1);
}

// How runs end

#[tokio::test]
async fn an_edit_is_denied_and_changes_nothing() {
    let world = World::new().await;
    let ended = world.run("edit").await;
    assert_eq!(ending(&ended), DENIED);
    assert_eq!(world.file(), ORIGINAL);
    let target = world.projects[0].folder.join("example.txt");
    let history = world.history(&ended).await;
    let started = SessionEventPayload::ToolStarted {
        call_id: "toolu_1".into(),
        tool: "Edit".into(),
        target: target.to_str().unwrap().into(),
    };
    let failed = SessionEventPayload::ToolFinished {
        call_id: "toolu_1".into(),
        outcome: ToolOutcome::Failed,
    };
    assert!(history.contains(&started) && history.contains(&failed));
    let asked = |p: &SessionEventPayload| matches!(p, SessionEventPayload::ApprovalAsked { .. });
    assert!(!history.iter().any(asked), "Task 7 decides what is shown");

    let request = ApprovalRequest {
        tool_name: "Edit".into(),
        input: json!({}),
        tool_use_id: "toolu_1".into(),
    };
    let session = stored_session(&world, false).await;
    assert!(adapter(&world).present(&session, &request).is_err());
}

#[tokio::test]
async fn two_edits_are_denied_one_after_the_other() {
    let world = World::new().await;
    let ended = world.run("two_edits").await;
    assert_eq!(ending(&ended), DENIED);
    assert_eq!(world.file(), ORIGINAL);
    let finished = |payload: SessionEventPayload| match payload {
        SessionEventPayload::ToolFinished { call_id, .. } => Some(call_id),
        _ => None,
    };
    let history = world.history(&ended).await;
    let finished: Vec<String> = history.into_iter().filter_map(finished).collect();
    assert_eq!(finished, ["toolu_1", "toolu_2"]);
}

#[tokio::test]
async fn a_failed_turn_can_be_continued() {
    let world = World::new().await;
    for (prompt, error) in [
        ("not_signed_in", "Not logged in · Please run /login"),
        ("budget", "Reached maximum budget ($5)"),
    ] {
        let ended = world.run(prompt).await;
        assert_eq!(ending(&ended), IDLE_FAILED, "{prompt}");
        assert_eq!(world.errors(&ended).await, [error]);
        assert!(ended.conversation_started);
        world.resume(&ended, "hello").await;
        assert_eq!(ending(&world.settled(&ended).await), SUCCEEDED);
    }
}

#[tokio::test]
async fn a_run_that_breaks_off_has_an_unknown_outcome() {
    let world = World::new().await;
    for (prompt, error) in [
        ("crash", "fatal: something broke"),
        (
            "malformed",
            "Part of this run's output could not be read, so its outcome is unknown.",
        ),
    ] {
        let ended = world.run(prompt).await;
        assert_eq!(ending(&ended), UNKNOWN, "{prompt}");
        assert_eq!(world.errors(&ended).await, [error]);
    }
}

#[tokio::test]
async fn a_lost_helper_never_ends_as_success() {
    let world = World::new().await;
    for (prompt, output) in [
        // Devpulse sees the first one itself, and learns of the others only from the output.
        ("helper_dies asked", vec!["done"]),
        ("helper_dies between", vec!["done"]),
        ("helper_dies closed", vec!["done"]),
    ] {
        let ended = world.run(prompt).await;
        assert_eq!(ending(&ended), UNKNOWN, "{prompt}");
        assert_eq!(world.errors(&ended).await, [HELPER_LOST], "{prompt}");
        assert_eq!(world.output(&ended).await, output);
        assert_eq!(world.file(), ORIGINAL);
    }
    // The CLI starts a helper that died again. If that works, nothing was lost.
    let ended = world.run("helper_dies restarted").await;
    assert_eq!(ending(&ended), DENIED);
}

#[tokio::test]
async fn a_slash_command_prompt_shows_the_reply_and_runs_nothing() {
    let world = World::new().await;
    let ended = world.run("/init now").await;
    let reply = "/init isn't available in this environment.";
    assert_eq!(world.output(&ended).await, [reply]);
    let history = world.history(&ended).await;
    let tool = |p: &SessionEventPayload| matches!(p, SessionEventPayload::ToolStarted { .. });
    assert!(!history.iter().any(tool));
    assert_eq!(world.file(), ORIGINAL);
    // The real CLI reports no `terminal_reason` here, and without one nothing is a success.
    assert_eq!(ending(&ended), UNKNOWN);
    assert!(ended.conversation_started);
}

#[tokio::test]
async fn a_process_that_never_reports_its_start_is_ended() {
    let config = SupervisorConfig {
        start_limit: Duration::from_millis(1500),
        ..limits()
    };
    let world = World::with(1, config, |_| {}).await;
    let ended = world.run("no_init").await;
    assert_eq!(ending(&ended), UNKNOWN);
    let errors = world.errors(&ended).await;
    assert!(matches!(&errors[..], [error] if error.contains("did not start in time")));
    assert!(!ended.conversation_started);
}

#[tokio::test]
async fn a_process_that_goes_silent_is_ended() {
    let config = SupervisorConfig {
        stall_limit: Duration::from_millis(1500),
        ..limits()
    };
    let world = World::with(1, config, |_| {}).await;
    let ended = world.run("silent").await;
    assert_eq!(ending(&ended), UNKNOWN);
    let errors = world.errors(&ended).await;
    assert!(matches!(&errors[..], [error] if error.contains("printed nothing")));
}

#[tokio::test]
async fn a_process_the_run_started_ends_with_it() {
    let world = World::new().await;
    let started = world.start("child_process").await;
    let two = || async { (world.service.provider.processes().unwrap() >= 3).then_some(()) };
    eventually("the CLI, its helper and its child", two).await;
    fs::write(world.projects[0].folder.join("go"), "").unwrap();
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), SUCCEEDED);
    world.assert_nothing_left().await;
}

#[tokio::test]
async fn the_run_folder_is_removed_when_the_run_ends() {
    let world = World::new().await;
    let started = world.start("silent").await;
    assert!(world.run_folder(&started).join("mcp.json").is_file());
    let stopped = world.stop(&started).await;
    assert_eq!(stopped.outcome, RunOutcome::Cancelled);
    world.assert_nothing_left().await;
    // Everything was released, so the session goes on at once.
    world.resume(&started, "hello").await;
    assert_eq!(ending(&world.settled(&started).await), SUCCEEDED);
    world.assert_nothing_left().await;
}

#[tokio::test]
async fn a_run_folder_that_windows_still_holds_is_removed_later() {
    let world = World::new().await;
    let adapter = adapter(&world);
    let session = stored_session(&world, false).await;
    drop(prepared(&adapter, &session).await);
    let folder = world.run_folder(&session);
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let held = File::options()
        .read(true)
        .share_mode(3)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&folder)
        .unwrap();

    let began = std::time::Instant::now();
    adapter.finished(&session);
    assert!(began.elapsed() < Duration::from_millis(100), "it blocked");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(folder.exists());
    drop(held);
    eventually("the folder to be removed", || async {
        (!folder.exists()).then_some(())
    })
    .await;
}

// Limits and refusals

const PROJECT_BUSY: &str =
    "Claude is already working in this project. Wait until it is done, or stop it first.";
const APP_BUSY: &str =
    "Claude is already working in three projects. Wait until one is done, or stop it first.";

#[tokio::test]
async fn a_second_run_in_the_same_project_is_refused_and_can_be_retried() {
    let world = World::new().await;
    let first = world.start("silent").await;
    let second = world.start("hello").await;
    // A definite failure: nothing was launched.
    assert_eq!(ending(&second), IDLE_FAILED);
    assert_eq!(world.errors(&second).await, [PROJECT_BUSY]);
    assert!(!world.run_folder(&second).exists());
    assert!(world.run_folder(&first).exists());
    assert_eq!(world.session(&first).await.state, SessionState::Running);

    world.stop(&first).await;
    world.resume(&second, "hello").await;
    let second = world.settled(&second).await;
    assert_eq!(ending(&second), SUCCEEDED);
    world.assert_nothing_left().await;
}

#[tokio::test]
async fn a_fourth_run_is_refused() {
    let world = World::with(4, limits(), |_| {}).await;
    let mut live = vec![];
    for project in 0..3 {
        live.push(world.try_start(project, "silent").await.unwrap());
    }
    let fourth = world.try_start(3, "hello").await.unwrap();
    assert_eq!(ending(&fourth), IDLE_FAILED);
    assert_eq!(world.errors(&fourth).await, [APP_BUSY]);
    world.stop(&live[1]).await;
    world.resume(&fourth, "hello").await;
    assert_eq!(ending(&world.settled(&fourth).await), SUCCEEDED);
    for session in [&live[0], &live[2]] {
        world.stop(session).await;
    }
    world.assert_nothing_left().await;
}

#[tokio::test]
async fn two_projects_run_at_the_same_time() {
    let world = World::with(2, limits(), |_| {}).await;
    let (first, second) = tokio::join!(world.try_start(0, "silent"), world.try_start(1, "silent"));
    for session in [first.unwrap(), second.unwrap()] {
        eventually("the conversation to start", || async {
            let session = world.session(&session).await;
            session.conversation_started.then_some(())
        })
        .await;
        world.stop(&session).await;
    }
    world.assert_nothing_left().await;
}

#[tokio::test]
async fn limits_hold_for_starts_at_the_same_moment() {
    let world = World::new().await;
    let adapter = adapter(&world);
    let sessions = [
        stored_session(&world, false).await,
        stored_session(&world, false).await,
    ];
    let (first, second) = tokio::join!(
        adapter.launch(&sessions[0], "hello", PIPE),
        adapter.launch(&sessions[1], "hello", PIPE)
    );
    assert!(first.is_ok());
    assert_eq!(refused(second), PROJECT_BUSY);
    assert_eq!(run_folders(&world.work), 1);
    adapter.finished(&sessions[0]);
    let _spec = prepared(&adapter, &sessions[1]).await;
    adapter.finished(&sessions[1]);
}

#[tokio::test]
async fn a_cancelled_start_releases_everything() {
    let world = World::new().await;
    let adapter = adapter(&world);
    let mut cancelled = 0;
    for delay in [0, 1, 2, 5, 10, 20, 40, 80, 160] {
        let session = stored_session(&world, false).await;
        let launch = adapter.launch(&session, "hello", PIPE);
        match timeout(Duration::from_millis(delay), launch).await {
            Err(_) => cancelled += 1,
            Ok(launched) => {
                launched.unwrap_or_else(|refusal| panic!("{}", refusal.reason));
                adapter.finished(&session);
            }
        }
        eventually("the folder to be removed", || async {
            (run_folders(&world.work) == 0).then_some(())
        })
        .await;
    }
    assert!(cancelled > 0);
    let session = stored_session(&world, false).await;
    let _spec = prepared(&adapter, &session).await;
    adapter.finished(&session);
}

#[tokio::test]
async fn a_start_without_current_consent_or_folder_is_refused() {
    let world = World::new().await;
    let adapter = adapter(&world);
    let project = &world.projects[0];
    let session = stored_session(&world, false).await;
    let launch = async |session: &CodingSession| {
        let refused = refused(adapter.launch(session, "hello", PIPE).await);
        assert_eq!(run_folders(&world.work), 0);
        refused
    };
    let not_allowed = "Claude is not allowed to work in this project.";
    let moved = "The project folder is not where it was when you allowed Claude to work in it.";

    // The session's own text never decides where a run works.
    let mut elsewhere = session.clone();
    elsewhere.root = world.dir.path().to_str().unwrap().into();
    assert_eq!(launch(&elsewhere).await, not_allowed);
    let mut older = session.clone();
    older.grant_generation = Uuid::new_v4();
    assert_eq!(launch(&older).await, not_allowed);

    // Something else is at the granted path now.
    let away = project.folder.with_extension("away");
    fs::rename(&project.folder, &away).unwrap();
    assert_eq!(launch(&session).await, moved);
    fs::write(&project.folder, "").unwrap();
    assert_eq!(launch(&session).await, moved);
    fs::remove_file(&project.folder).unwrap();
    let elsewhere = plain(&world.dir.path().canonicalize().unwrap()).join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    junction(&project.folder, &elsewhere);
    assert_eq!(launch(&session).await, moved);
    fs::remove_dir(&project.folder).unwrap();
    fs::rename(&away, &project.folder).unwrap();

    let _spec = prepared(&adapter, &session).await;
    adapter.finished(&session);
    world.repo.set_trust(project.id, false).await.unwrap();
    let session = CodingSession {
        run_id: Uuid::new_v4(),
        ..session
    };
    eventually("the folder to be removed", || async {
        (run_folders(&world.work) == 0).then_some(())
    })
    .await;
    assert_eq!(launch(&session).await, not_allowed);
}

#[tokio::test]
async fn a_start_without_its_programs_is_refused_and_can_be_retried() {
    let missing = r"C:\missing\missing.exe";
    let no_helper = World::with(1, limits(), |config| config.helper = missing.into()).await;
    let ended = no_helper.start("hello").await;
    assert_eq!(ending(&ended), IDLE_FAILED);
    let text = "A part of Devpulse is missing. Install Devpulse again.";
    assert_eq!(no_helper.errors(&ended).await, [text]);
    no_helper.assert_nothing_left().await;

    let source = CliSource::Test(missing.into());
    let no_cli = World::with(1, limits(), |config| config.cli = source).await;
    let ended = no_cli.start("hello").await;
    assert_eq!(ending(&ended), IDLE_FAILED);
    let text = "Claude Code was not found on this computer.";
    assert_eq!(no_cli.errors(&ended).await, [text]);
    // Twice, because the first must not keep the project.
    no_cli.resume(&ended, "hello").await;
    assert_eq!(no_cli.errors(&ended).await, [text, text]);
    no_cli.assert_nothing_left().await;
}

#[tokio::test]
async fn the_program_is_checked_again_at_every_launch() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("claude.exe");
    fs::copy(env!("CARGO_BIN_EXE_devpulse-fake-claude"), &program).unwrap();
    let source = CliSource::Test(program.clone());
    let world = World::with(1, limits(), |config| config.cli = source).await;
    let ended = world.run("hello").await;
    assert_eq!(ending(&ended), SUCCEEDED);

    // Another program that does not even report a version.
    fs::copy(env!("CARGO_BIN_EXE_devpulse-simulated-provider"), &program).unwrap();
    world.resume(&ended, "hello").await;
    let ended = world.session(&ended).await;
    assert_eq!(ending(&ended), IDLE_FAILED);
    let text = "Claude Code could not be checked, so it was not started.";
    assert_eq!(world.errors(&ended).await, [text]);
}

#[tokio::test]
async fn a_version_that_was_not_checked_is_not_started() {
    let program = Program::new();
    fs::write(program.path.with_extension("version"), "2.1.351").unwrap();
    let world = program.world(None).await;
    let ended = world.start("hello").await;
    assert_eq!(ending(&ended), IDLE_FAILED);
    let text =
        "The installed version of Claude Code was not checked for Devpulse, so it was not started.";
    assert_eq!(world.errors(&ended).await, [text]);
    world.assert_nothing_left().await;
}

/// One project whose folder has this path, with consent.
struct OneProject(CodingSession);

#[async_trait::async_trait]
impl StoredProjects for OneProject {
    async fn projects(&self) -> Result<Vec<devpulse_core::Project>, Refusal> {
        Ok(vec![devpulse_core::Project {
            id: self.0.project_id,
            name: "Fixture".into(),
            root_path: self.0.root.clone().into(),
            trusted: true,
        }])
    }

    async fn consent(&self, project_id: Uuid) -> Result<Option<SessionGrant>, Refusal> {
        Ok(Some(SessionGrant {
            project_id,
            provider: SessionProviderKind::Claude,
            generation: self.0.grant_generation,
            root: self.0.root.clone(),
        }))
    }
}

#[tokio::test]
async fn a_folder_on_another_computer_is_refused() {
    let world = World::new().await;
    let mut session = stored_session(&world, false).await;
    for root in [
        r"\\?\UNC\localhost\share\project",
        r"\\localhost\share\project",
    ] {
        session.root = root.into();
        let mut config = config(&world.repo, &world.work);
        config.stored = Arc::new(OneProject(session.clone()));
        let launch = ClaudeAdapter::new(config)
            .launch(&session, "hello", PIPE)
            .await;
        let text = "Claude can only work in a folder on a drive of this computer.";
        assert_eq!(refused(launch), text);
        assert_eq!(run_folders(&world.work), 0);
    }
}

#[tokio::test]
async fn only_a_uuid_is_passed_on_as_the_conversation() {
    let world = World::new().await;
    let adapter = adapter(&world);
    let good = stored_session(&world, true).await;
    let id = good.external_id.clone().unwrap();
    for id in [
        None,
        Some(String::new()),
        Some("--dangerously-skip-permissions".into()),
        Some(format!("{{{id}}}")),
        Some(format!("{id} ")),
    ] {
        let mut session = good.clone();
        session.external_id = id;
        assert!(adapter.launch(&session, "hello", PIPE).await.is_err());
        assert_eq!(run_folders(&world.work), 0);
    }
    let _spec = prepared(&adapter, &good).await;
    adapter.finished(&good);
}

// A slow check

const SLOW: &str = "Claude Code took too long to check, so it was not started. Try again.";

/// A copy of the fake CLI that only one test uses.
struct Program {
    path: PathBuf,
    _dir: tempfile::TempDir,
}

impl Program {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claude.exe");
        fs::copy(env!("CARGO_BIN_EXE_devpulse-fake-claude"), &path).unwrap();
        Self { path, _dir: dir }
    }

    /// Makes every check of the version take this long.
    fn delay(&self, delay: Duration) {
        let file = self.path.with_extension("delay");
        fs::write(file, delay.as_millis().to_string()).unwrap();
    }

    /// Nothing checks or runs the program.
    async fn released(&self) {
        eventually("the program to be released", || async {
            File::options().write(true).open(&self.path).ok()
        })
        .await;
    }

    async fn being_checked(&self) {
        eventually("the program to be checked", || async {
            File::options().write(true).open(&self.path).err()
        })
        .await;
    }

    async fn world(&self, prepare: Option<Duration>) -> World {
        let source = CliSource::Test(self.path.clone());
        let world = World::with(1, limits(), |config| {
            config.cli = source;
            config.limits.prepare = prepare.unwrap_or(config.limits.prepare);
        });
        world.await
    }
}

fn start_in_background(
    world: &World,
) -> tokio::task::JoinHandle<Result<CodingSession, SessionError>> {
    let (service, project) = (world.service.clone(), &world.projects[0]);
    let (id, task) = (project.id, project.task);
    let start = CommandKind::Start {
        prompt: "hello".into(),
    };
    tokio::spawn(async move {
        service
            .execute(id, Some(task), None, Uuid::new_v4(), start, now())
            .await
    })
}

#[tokio::test]
async fn a_check_that_takes_too_long_is_refused_and_can_be_retried() {
    let program = Program::new();
    program.delay(LONG);
    let world = program.world(Some(Duration::from_secs(4))).await;

    let ended = world.start("hello").await;

    assert_eq!(ending(&ended), IDLE_FAILED);
    assert_eq!(world.errors(&ended).await, [SLOW]);
    program.released().await;
    world.assert_nothing_left().await;
    program.delay(Duration::ZERO);
    world.resume(&ended, "hello").await;
    assert_eq!(ending(&world.settled(&ended).await), SUCCEEDED);
}

#[tokio::test]
async fn a_start_may_take_longer_than_other_commands() {
    let program = Program::new();
    program.delay(PROVIDER_TIMEOUT + Duration::from_millis(500));
    let world = program.world(None).await;
    let began = std::time::Instant::now();
    let started = world.start("hello").await;
    assert!(began.elapsed() > PROVIDER_TIMEOUT);
    assert_eq!(ending(&world.settled(&started).await), SUCCEEDED);
    let limits = LaunchLimits::default();
    assert!(limits.launch >= limits.prepare + PROVIDER_TIMEOUT);
}

#[tokio::test]
async fn a_start_can_be_stopped_during_a_slow_check() {
    let program = Program::new();
    program.delay(LONG);
    let world = program.world(None).await;
    let start = start_in_background(&world);
    program.being_checked().await;
    let project = world.projects[0].id;
    let session = world.repo.list_sessions(project, None).await.unwrap();

    let began = std::time::Instant::now();
    let stopped = world.stop(&session[0]).await;

    assert!(began.elapsed() < PROVIDER_TIMEOUT);
    let cancelled = (SessionState::Interrupted, RunOutcome::Cancelled);
    assert_eq!(ending(&stopped), cancelled);
    assert_eq!(start.await.unwrap(), Err(SessionError::Unavailable));
    assert_eq!(ending(&world.session(&stopped).await), cancelled);
    program.released().await;
    world.assert_nothing_left().await;
    program.delay(Duration::ZERO);
    world.resume(&stopped, "hello").await;
    assert_eq!(ending(&world.settled(&stopped).await), SUCCEEDED);
}

#[test]
fn closing_the_app_does_not_wait_for_a_slow_check() {
    let program = Program::new();
    program.delay(LONG);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let world = runtime.block_on(async {
        let world = program.world(None).await;
        start_in_background(&world);
        program.being_checked().await;
        world
    });

    let began = std::time::Instant::now();
    drop(runtime);

    assert!(began.elapsed() < PROVIDER_TIMEOUT);
    let checked = tokio::runtime::Runtime::new().unwrap();
    checked.block_on(program.released());
    assert_eq!(run_folders(&world.work), 0);
}

// Leftovers

/// `target` must not contain anything that `cmd` expands.
fn junction(link: &Path, target: &Path) {
    let made = Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .args([link.file_name().unwrap(), target.as_os_str()])
        .current_dir(plain(link.parent().unwrap()))
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

#[tokio::test]
async fn leftover_folders_are_removed_without_touching_anything_else() {
    let dir = tempfile::tempdir().unwrap();
    let root = plain(&dir.path().canonicalize().unwrap());
    let outside = root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("mcp.json"), "keep").unwrap();
    let work = root.join("claude-runs");
    // Without any earlier run there is nothing to do.
    remove_leftovers(&work);
    fs::create_dir(&work).unwrap();
    let folder = |content: &[&str]| {
        let folder = work.join(Uuid::new_v4().to_string());
        fs::create_dir(&folder).unwrap();
        for name in content {
            fs::write(folder.join(name), "{}").unwrap();
        }
        folder
    };
    let complete = folder(&["mcp.json", "settings.json"]);
    let partial = folder(&[]);
    let with_link = folder(&["mcp.json"]);
    junction(&with_link.join("link"), &outside);
    let link = work.join(Uuid::new_v4().to_string());
    junction(&link, &outside);
    let live = folder(&["mcp.json", "settings.json"]);
    // Only the second file, so that nothing may be removed before it is found to be in use.
    let _held = File::options()
        .read(true)
        .share_mode(1)
        .open(live.join("settings.json"))
        .unwrap();
    fs::create_dir(work.join("not a run")).unwrap();

    remove_leftovers(&work);

    for gone in [complete, partial, with_link, link] {
        assert!(gone.symlink_metadata().is_err());
    }
    assert!(live.join("mcp.json").exists() && live.join("settings.json").exists());
    assert!(work.join("not a run").exists());
    assert_eq!(
        fs::read_to_string(outside.join("mcp.json")).unwrap(),
        "keep"
    );

    // A link in place of the whole folder is not followed either.
    let linked = root.join("linked-runs");
    let target = root.join("target");
    let inside = target.join(Uuid::new_v4().to_string());
    fs::create_dir_all(&inside).unwrap();
    junction(&linked, &target);
    remove_leftovers(&linked);
    assert!(inside.exists());
}

#[tokio::test]
async fn a_new_adapter_removes_leftovers_but_not_the_folder_of_a_live_run() {
    let world = World::new().await;
    let started = world.start("silent").await;
    let leftover = world.work.join(Uuid::new_v4().to_string());
    fs::create_dir(&leftover).unwrap();
    let _another = adapter(&world);
    assert!(!leftover.exists());
    assert!(world.run_folder(&started).join("settings.json").exists());
    world.stop(&started).await;
    world.assert_nothing_left().await;
}
