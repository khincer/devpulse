//! Runs the user's installed Claude Code for a session. The supervisor starts and ends the
//! process. This decides what is started, checks what it says about its own settings, and reads
//! how it ended.
//!
//! The arguments are the profile that `scripts/claude-conformance` has checked with the real
//! program. A test compares them.
use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{self, File},
    io,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use async_trait::async_trait;
use chrono::Utc;
use devpulse_adapters::local_drive;
use devpulse_core::*;
use serde_json::{Value, json};
use tokio::{
    runtime::Handle,
    task::spawn_blocking,
    time::{sleep, timeout},
};
use uuid::Uuid;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

use crate::{
    approval_ipc::ApprovalRequest,
    approval_mcp::{PIPE_VARIABLE, RUN_VARIABLE},
    approval_request::Shown,
    claude_cli::{
        CheckedCli, ClaudeReadiness, Lookup, ReadinessState, VERIFIED_VERSIONS, Variables,
        child_environment, final_path, find, readiness, sign_in, user_path, verify,
    },
    claude_policy,
    run_approvals::RECHECK_LIMIT,
    run_stream::{activity, failure_text, is_failure, outcome},
    run_supervisor::{LaunchSpec, Refusal, RunAdapter, RunFacts},
};

const UNEXPECTED: &str = "Claude started with settings Devpulse did not expect.";
const EARLY: &str =
    "Claude reported a result before it reported how it started, so its outcome is unknown.";
const GONE: &str = "This conversation can't be continued. Either it was stopped before Claude Code saved it, or it was deleted outside Devpulse. Start a new session.";
const FOUND: &str = "Devpulse found the conversation again. Send your message again.";
const SIGNED_OUT: &str =
    "Claude Code isn't signed in. Run claude auth login in a terminal, then try again.";
const NOT_LOGGED_IN: &str = "Not logged in · Please run /login";
const NOT_STARTED: &str = "Claude could not be started. Try again.";
const SLOW: &str = "Claude Code took too long to check, so it was not started. Try again.";
const NOT_ALLOWED: &str = "Claude is not allowed to work in this project.";
const MOVED: &str = "The project folder is not where it was when you allowed Claude to work in it.";
const NOT_LOCAL: &str = "Claude can only work in a folder on a drive of this computer.";

/// The [`SupervisorConfig::exit_limit`] of Claude. Leaves an approval that is being checked
/// enough time to be answered. A stop can wait this long twice, first for a start that is being
/// prepared and then for its processes, and still ends before the service gives up on it.
///
/// [`SupervisorConfig::exit_limit`]: crate::run_supervisor::SupervisorConfig::exit_limit
pub const EXIT_LIMIT: Duration = Duration::from_millis(2400);
const _: () = assert!(
    EXIT_LIMIT.as_millis() > RECHECK_LIMIT.as_millis()
        && 2 * EXIT_LIMIT.as_millis() < PROVIDER_TIMEOUT.as_millis()
);

const SERVER: &str = "devpulse_approvals";
const MCP_FILE: &str = "mcp.json";
const SETTINGS_FILE: &str = "settings.json";
/// Sorted.
const TOOLS: [&str; 5] = ["Edit", "Glob", "Grep", "Read", "Write"];
/// Files that often hold secrets. Claude Code ignores case here, and applies the rules to
/// `Grep` too.
pub(crate) const DENIED: [&str; 19] = [
    "**/.env",
    "**/.env.*",
    "**/*.pem",
    "**/*.key",
    "**/*.pfx",
    "**/id_rsa*",
    "**/id_ed25519*",
    "**/.npmrc",
    "**/.netrc",
    "**/*.tfstate*",
    "**/*.tfvars",
    "**/*.tfvars.json",
    "**/credentials*.json",
    "**/*.p12",
    "**/id_ecdsa*",
    "**/.pypirc",
    "**/.git-credentials",
    "**/.aws/credentials",
    "**/.git/config",
];
/// How the result of a change starts when Claude Code could not ask for permission, as recorded
/// for `Edit`. No ordinary failure that was recorded starts like this, but one could. The
/// outcome would then be unknown instead of a success.
const NOT_ASKED: [&str; 2] = [
    "<tool_use_error>Error calling tool (Edit): ",
    "<tool_use_error>Error calling tool (Write): ",
];
/// Waits before removing a folder again. Windows can hold one for a moment.
const REMOVAL_RETRIES: [Duration; 8] = [
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
];

/// What Devpulse has stored about projects. It alone decides where a run works.
#[async_trait]
pub trait StoredProjects: Send + Sync + 'static {
    async fn projects(&self) -> Result<Vec<Project>, Refusal>;
    /// The user's current consent to use Claude in a project.
    async fn consent(&self, project_id: Uuid) -> Result<Option<SessionGrant>, Refusal>;
}

#[async_trait]
impl<R: ProjectRepository + SessionRepository + 'static> StoredProjects for R {
    async fn projects(&self) -> Result<Vec<Project>, Refusal> {
        let projects = self.list_projects().await;
        projects.map_err(|_| Refusal::new("the projects could not be read"))
    }

    async fn consent(&self, project_id: Uuid) -> Result<Option<SessionGrant>, Refusal> {
        let consent = self.grant(project_id, SessionProviderKind::Claude).await;
        consent.map_err(|_| Refusal::new("the consent could not be read"))
    }
}

/// Which program is run.
pub enum CliSource {
    /// The user's own Claude Code, found and checked at every launch.
    Installed,
    /// A test program in its place, whose signature is not checked.
    #[cfg(debug_assertions)]
    Test(PathBuf),
}

pub struct ClaudeConfig {
    pub cli: CliSource,
    /// The approval helper.
    pub helper: PathBuf,
    /// Holds one private folder for each run, and nothing else.
    pub work: PathBuf,
    pub stored: Arc<dyn StoredProjects>,
    pub limits: LaunchLimits,
}

/// How long a start may take.
#[derive(Debug, Clone, Copy)]
pub struct LaunchLimits {
    /// Until everything is checked. After this, the start is refused and can be tried again.
    pub prepare: Duration,
    /// Until the prompt is written. After this, nobody knows whether Claude got it, so this
    /// must leave enough time to create the process.
    pub launch: Duration,
}

impl Default for LaunchLimits {
    /// The first check after Windows starts reads the whole program, over 300 MB.
    fn default() -> Self {
        Self {
            prepare: Duration::from_secs(15),
            launch: Duration::from_secs(20),
        }
    }
}

pub struct ClaudeAdapter {
    config: ClaudeConfig,
    live: LiveRuns,
}

type LiveRuns = Mutex<HashMap<Uuid, Live>>;

/// A run from the start of its preparation until none of its processes are left.
struct Live {
    /// What its `init` message must report. Empty until that is known, which matches nothing.
    version: String,
    folder: String,
    /// The files in its private folder, which nobody can change or delete while they are open.
    files: Vec<File>,
}

/// Releases a run that is not launched, however its preparation ends.
struct Preparing<'a> {
    adapter: &'a ClaudeAdapter,
    run_id: Uuid,
    launched: bool,
}

impl Drop for Preparing<'_> {
    fn drop(&mut self) {
        if !self.launched {
            self.adapter.release(self.run_id);
        }
    }
}

impl ClaudeAdapter {
    /// Also removes what earlier runs left behind.
    pub fn new(config: ClaudeConfig) -> Self {
        remove_leftovers(&config.work);
        Self {
            config,
            live: Mutex::default(),
        }
    }

    fn live(&self) -> MutexGuard<'_, HashMap<Uuid, Live>> {
        self.live.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn begin(&self, session: &CodingSession) -> Preparing<'_> {
        let run = Live {
            version: String::new(),
            folder: String::new(),
            files: vec![],
        };
        self.live().insert(session.run_id, run);
        Preparing {
            adapter: self,
            run_id: session.run_id,
            launched: false,
        }
    }

    fn run_folder(&self, run_id: Uuid) -> PathBuf {
        self.config.work.join(run_id.to_string())
    }

    fn release(&self, run_id: Uuid) {
        // Closes the files, so that the folder can be removed.
        drop(self.live().remove(&run_id));
        let folder = self.run_folder(run_id);
        match Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn(remove_with_retries(folder))),
            Err(_) => drop(remove_folder(&folder)),
        }
    }

    /// Checks everything and writes the private folder. Can be dropped at any await.
    async fn prepare(
        &self,
        session: &CodingSession,
        prompt: &str,
        pipe: &str,
    ) -> Result<LaunchSpec, Refusal> {
        let mut preparing = self.begin(session);
        let conversation = conversation(session)?;
        let projects = self.config.stored.projects().await?;
        let root = self
            .allowed_root(session, &projects)
            .await?
            .ok_or_else(|| refusal("the project has no current consent", NOT_ALLOWED))?;
        let opened = spawn_blocking(move || open_root(&root)).await;
        let (folder, held_folder) =
            opened.map_err(|_| Refusal::new("the folder check failed"))??;
        if !self.config.helper.is_file() {
            return Err(refusal(
                "the approval helper is missing",
                "A part of Devpulse is missing. Install Devpulse again.",
            ));
        }
        fs::create_dir_all(&self.config.work)?;
        let lookup = lookup(projects, self.config.work.clone());
        let cli = self.cli(&lookup).await.map_err(not_usable)?;

        // Last and without waiting in between, so that nothing can interrupt it half done.
        let files = self.write_run_folder(session.run_id, pipe)?;
        if let Some(run) = self.live().get_mut(&session.run_id) {
            run.version = cli.version.clone();
            run.folder = folder.clone();
            run.files = files;
        }
        preparing.launched = true;
        Ok(LaunchSpec {
            args: self.arguments(session, conversation),
            env: child_environment(&lookup.env, &cli),
            cwd: folder.into(),
            stdin: prompt.into(),
            program: cli.path,
            held: vec![cli.file, held_folder],
        })
    }

    /// Finds, checks and holds the program, and refuses it unless it is signed in with a
    /// subscription right now. Otherwise the prompt could be sent under a key that the user set
    /// up since Devpulse last looked.
    async fn cli(&self, lookup: &Lookup) -> Result<CheckedCli, ReadinessState> {
        let (cli, signed_in) = match &self.config.cli {
            CliSource::Installed => {
                let place = lookup.clone();
                let found = spawn_blocking(move || find(&place.env, &place.project_roots));
                let path = found.await.map_err(|_| ReadinessState::CheckFailed)??;
                let cli = verify(&path, lookup).await?;
                let signed_in = sign_in(&cli, lookup).await;
                (cli, signed_in)
            }
            #[cfg(debug_assertions)]
            CliSource::Test(path) => {
                let checks = crate::claude_cli::Checks::stand_in(|_, _| true, STAND_IN_LIMIT);
                let cli = checks.verify(path, lookup).await?;
                let signed_in = checks.sign_in(&cli, lookup).await;
                (cli, signed_in)
            }
        };
        match signed_in {
            ReadinessState::Ready => Ok(cli),
            refused => Err(refused),
        }
    }

    /// Writes the private folder and keeps its files from being changed.
    fn write_run_folder(&self, run_id: Uuid, pipe: &str) -> io::Result<Vec<File>> {
        let folder = self.run_folder(run_id);
        fs::create_dir(&folder)?;
        let env = json!({PIPE_VARIABLE: pipe, RUN_VARIABLE: run_id});
        let helper = json!({"command": self.config.helper, "args": [], "env": env});
        let deny = DENIED.map(|pattern| format!("Read({pattern})"));
        [
            (MCP_FILE, json!({"mcpServers": {SERVER: helper}})),
            (SETTINGS_FILE, json!({"permissions": {"deny": deny}})),
        ]
        .into_iter()
        .map(|(name, content)| {
            let path = folder.join(name);
            fs::write(&path, content.to_string())?;
            File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(path)
        })
        .collect()
    }

    fn arguments(&self, session: &CodingSession, conversation: &str) -> Vec<OsString> {
        // The command does not say it: the first run can end before the conversation exists.
        let conversation_flag = if session.conversation_started {
            "--resume"
        } else {
            "--session-id"
        };
        let folder = self.run_folder(session.run_id);
        let mut args: Vec<OsString> = [
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            conversation_flag,
            conversation,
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
        ]
        .map(Into::into)
        .into();
        args.extend(["--settings".into(), folder.join(SETTINGS_FILE).into()]);
        args.extend(["--mcp-config".into(), folder.join(MCP_FILE).into()]);
        args.extend([
            "--permission-prompt-tool".into(),
            format!("mcp__{SERVER}__decide").into(),
        ]);
        args.extend(["--max-budget-usd".into(), "5.00".into()]);
        args
    }

    /// The first setting in an `init` message that is not exactly what the run was told.
    fn unexpected(&self, session: &CodingSession, init: &Value) -> Option<&'static str> {
        let live = self.live();
        let Some(run) = live.get(&session.run_id) else {
            return Some("run");
        };
        let mut tools: Vec<_> = list(&init["tools"]).iter().map(Value::as_str).collect();
        tools.sort_unstable();
        let servers = list(&init["mcp_servers"]);
        let built_in = |plugin: &Value| {
            let name = plugin["name"].as_str();
            let source = name.map(|name| format!("{name}@builtin"));
            source.is_some_and(|source| plugin["source"] == source) && plugin["path"] == "builtin"
        };
        let expected = [
            ("tools", tools == TOOLS.map(Some)),
            (
                "mcp_servers",
                servers.len() == 1
                    && servers[0]["name"] == SERVER
                    && servers[0]["status"] == "connected",
            ),
            ("permissionMode", init["permissionMode"] == "default"),
            (
                "claude_code_version",
                init["claude_code_version"] == run.version,
            ),
            ("cwd", init["cwd"] == run.folder),
            (
                "additional_directories",
                init["additional_directories"] == json!([]),
            ),
            (
                "session_id",
                session.external_id.is_some()
                    && init["session_id"].as_str() == session.external_id.as_deref(),
            ),
            ("apiKeySource", init["apiKeySource"] == "none"),
            (
                "plugins",
                init["plugins"].is_array() && list(&init["plugins"]).iter().all(built_in),
            ),
        ];
        let wrong = expected.into_iter().find(|(_, as_expected)| !as_expected);
        wrong.map(|(field, _)| field)
    }
}

fn lookup(projects: Vec<Project>, folder: PathBuf) -> Lookup {
    Lookup {
        env: Variables::from_iter(std::env::vars_os()),
        project_roots: projects
            .into_iter()
            .map(|project| project.root_path)
            .collect(),
        folder,
    }
}

/// Whether the installed Claude Code could be used now. It is run in `folder`, which must exist.
pub async fn installed_readiness(
    stored: &dyn StoredProjects,
    helper: &Path,
    folder: &Path,
) -> ClaudeReadiness {
    if !helper.is_file() {
        return ReadinessState::HelperMissing.into();
    }
    match stored.projects().await {
        Ok(projects) => readiness(&lookup(projects, folder.into())).await,
        Err(_) => ReadinessState::CheckFailed.into(),
    }
}

#[cfg(debug_assertions)]
const STAND_IN_LIMIT: Duration = Duration::from_secs(10);

#[async_trait]
impl RunAdapter for ClaudeAdapter {
    fn kind(&self) -> SessionProviderKind {
        SessionProviderKind::Claude
    }

    fn launch_timeout(&self) -> Duration {
        self.config.limits.launch
    }

    async fn launch(
        &self,
        session: &CodingSession,
        prompt: &str,
        pipe: &str,
    ) -> Result<LaunchSpec, Refusal> {
        let prepared = timeout(
            self.config.limits.prepare,
            self.prepare(session, prompt, pipe),
        );
        prepared
            .await
            .unwrap_or_else(|_| Err(refusal("the check took too long", SLOW)))
    }

    fn not_started(&self) -> (SessionState, Option<&'static str>) {
        (SessionState::Idle, Some(NOT_STARTED))
    }

    fn message(
        &self,
        session: &CodingSession,
        run: &mut RunFacts,
        message: &Value,
    ) -> Result<Vec<SessionEventPayload>, String> {
        if message["type"] == "system" && message["subtype"] == "init" {
            if let Some(field) = self.unexpected(session, message) {
                // Never its value, which can be a private path.
                tracing::warn!(field, "Claude reported an unexpected setting");
                return Err(UNEXPECTED.into());
            }
            // From here on, only `--resume` continues the conversation.
            let first = run.init.is_none();
            return Ok(first
                .then_some(SessionEventPayload::ConversationStarted)
                .into_iter()
                .collect());
        }
        run.refused |= !list(&message["permission_denials"]).is_empty();
        run.bridge_lost |=
            message["type"] == "user" && list(&message["message"]["content"]).iter().any(not_asked);
        if run.init.is_none() {
            run.early_result |= message["type"] == "result";
            return Ok(vec![]);
        }
        // The end of the run says the same in a way that helps.
        let is_repeated = |shown: &SessionEventPayload| matches!(shown, SessionEventPayload::OutputAdded { text } if text == NOT_LOGGED_IN);
        let mut shown = activity(message);
        if message["error"] == "authentication_failed" {
            shown.retain(|shown| !is_repeated(shown));
        }
        for shown in &mut shown {
            if let SessionEventPayload::ErrorReported { message } = shown {
                *message = explained(std::mem::take(message));
            }
        }
        Ok(shown)
    }

    fn present(
        &self,
        session: &CodingSession,
        request: &ApprovalRequest,
        deadline: Duration,
    ) -> Result<Shown, &'static str> {
        claude_policy::present(granted_root(session), request, Utc::now(), deadline)
    }

    fn still_valid(&self, session: &CodingSession, shown: &Shown) -> bool {
        claude_policy::still_valid(granted_root(session), shown)
    }

    async fn still_allowed(&self, session: &CodingSession) -> Result<bool, Refusal> {
        let projects = self.config.stored.projects().await?;
        let root = self.allowed_root(session, &projects).await?;
        Ok(root.is_some())
    }

    /// Claude Code would go on without being able to ask, and report success.
    fn ends_without_helper(&self) -> bool {
        true
    }

    fn closing(
        &self,
        session: &CodingSession,
        facts: &RunFacts,
        code: Option<i32>,
        stderr: &str,
    ) -> Vec<SessionEventPayload> {
        let exists = conversation_exists(session, facts, code, stderr);
        exists
            .then_some(SessionEventPayload::ConversationStarted)
            .into_iter()
            .collect()
    }

    /// A failed turn leaves a conversation that can be continued, so the session stays idle. Only
    /// one whose conversation is gone ends as failed, which nothing can continue.
    fn ended(
        &self,
        session: &CodingSession,
        facts: &RunFacts,
        code: Option<i32>,
        stderr: &str,
    ) -> (SessionState, RunOutcome, Option<String>) {
        if conversation_is_gone(session, facts, code, stderr) {
            return (SessionState::Failed, RunOutcome::Failed, Some(GONE.into()));
        }
        if conversation_exists(session, facts, code, stderr) {
            return (SessionState::Idle, RunOutcome::Failed, Some(FOUND.into()));
        }
        let outcome = if facts.init.is_none() || facts.early_result {
            RunOutcome::Unknown
        } else {
            outcome(code, facts)
        };
        let state = match outcome {
            RunOutcome::Succeeded
            | RunOutcome::Denied
            | RunOutcome::Refused
            | RunOutcome::Failed => SessionState::Idle,
            _ => SessionState::Interrupted,
        };
        let early = facts.early_result.then(|| EARLY.into());
        let error = failure_text(facts, code, stderr).map(explained);
        (state, outcome, error.or(early))
    }

    fn finished(&self, session: &CodingSession) {
        self.release(session.run_id);
    }
}

impl ClaudeAdapter {
    /// The stored folder of the project, if the consent that the session was started with is
    /// still the current one.
    async fn allowed_root(
        &self,
        session: &CodingSession,
        projects: &[Project],
    ) -> Result<Option<PathBuf>, Refusal> {
        let consent = self.config.stored.consent(session.project_id).await?;
        let consent = consent.filter(|consent| {
            consent.generation == session.grant_generation && consent.root == session.root
        });
        let project = projects
            .iter()
            .find(|project| project.id == session.project_id && project.trusted);
        Ok(match (consent, project) {
            (Some(consent), Some(project)) if project.root_path == Path::new(&consent.root) => {
                Some(project.root_path.clone())
            }
            _ => None,
        })
    }
}

/// The folder that the run was started in. [`ClaudeAdapter::allowed_root`] compared it with what
/// is stored.
fn granted_root(session: &CodingSession) -> &Path {
    Path::new(&session.root)
}

/// Only a UUID as Devpulse creates it, because it becomes an argument.
fn conversation(session: &CodingSession) -> Result<&str, Refusal> {
    let id = session.external_id.as_deref();
    let is_uuid = |id: &&str| Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == **id);
    id.filter(is_uuid)
        .ok_or(Refusal::new("the session has no usable conversation ID"))
}

/// Claude Code names a command that only its own terminal has.
fn explained(error: String) -> String {
    match error.as_str() {
        NOT_LOGGED_IN => SIGNED_OUT.into(),
        _ => error,
    }
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn refusal(reason: &str, text: &str) -> Refusal {
    Refusal {
        reason: reason.into(),
        text: Some(text.into()),
    }
}

fn not_usable(state: ReadinessState) -> Refusal {
    let text = match state {
        ReadinessState::NotInstalled => "Claude Code was not found on this computer.",
        ReadinessState::UnsupportedInstall => {
            "This installation of Claude Code is not supported. Install the native version."
        }
        ReadinessState::UntrustedExecutable => {
            "Devpulse couldn't confirm that this Claude Code comes from Anthropic, so it won't run it."
        }
        ReadinessState::VersionNotVerified => {
            return refusal(
                "Claude Code is not usable: its version is not verified",
                &format!(
                    "This version of Claude Code hasn't been verified with Devpulse yet. Verified versions: {}.",
                    VERIFIED_VERSIONS.join(", ")
                ),
            );
        }
        ReadinessState::NotSignedIn => SIGNED_OUT,
        ReadinessState::UnsupportedSignIn => {
            "Devpulse uses only a Claude subscription sign-in, so it won't use the current one. Run claude auth login in a terminal, then try again."
        }
        ReadinessState::UnsupportedConfigFolder => {
            "CLAUDE_CONFIG_DIR names a folder that Devpulse cannot use, so Claude was not started."
        }
        _ => "The check of Claude Code didn't finish, so it was not started. Try again.",
    };
    refusal(&format!("Claude Code is not usable: {state:?}"), text)
}

/// Opens the folder, so that it stays where it is until the process exists, and returns its path
/// without the `\\?\` prefix. `root` is stored without links, so it must resolve to itself.
fn open_root(root: &Path) -> Result<(String, File), Refusal> {
    let moved = || refusal("the project folder was moved", MOVED);
    if !local_drive(root) {
        return Err(refusal("the project folder is not local", NOT_LOCAL));
    }
    let missing = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => moved(),
        _ => error.into(),
    };
    let folder = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)
        .map_err(missing)?;
    // Of the opened folder, because the path can lead somewhere else by now.
    let resolved = final_path(&folder).map_err(missing)?;
    if resolved.as_os_str() != root.as_os_str() || !folder.metadata()?.is_dir() {
        return Err(moved());
    }
    let plain = user_path(resolved).into_os_string().into_string().ok();
    let plain = plain.filter(|path| !path.starts_with(r"\\"));
    let plain = plain.ok_or_else(|| {
        refusal(
            "the project path is not usable",
            "Claude cannot work in this folder, because its path is too long or has an unusual name.",
        )
    })?;
    Ok((plain, folder))
}

/// Whether the run ended at once because its conversation already exists. That happens when an
/// earlier run was ended before Devpulse read its `init` message.
fn conversation_exists(
    session: &CodingSession,
    facts: &RunFacts,
    code: Option<i32>,
    stderr: &str,
) -> bool {
    let Some(id) = &session.external_id else {
        return false;
    };
    let text = format!("Error: Session ID {id} is already in use.");
    code == Some(1)
        && facts.init.is_none()
        && facts.result.is_none()
        && stderr.lines().any(|line| line.trim_end() == text)
}

/// Whether Claude Code did not find the conversation that it was told to continue.
fn conversation_is_gone(
    session: &CodingSession,
    facts: &RunFacts,
    code: Option<i32>,
    stderr: &str,
) -> bool {
    let Some(id) = &session.external_id else {
        return false;
    };
    let text = format!("No conversation found with session ID: {id}");
    session.conversation_started
        && code == Some(1)
        && facts.init.is_none()
        && facts.result.as_ref().is_none_or(is_failure)
        && stderr.lines().any(|line| line.trim_end() == text)
}

fn not_asked(block: &Value) -> bool {
    let text = block["content"].as_str().unwrap_or_default();
    block["type"] == "tool_result"
        && block["is_error"] == true
        && NOT_ASKED.iter().any(|start| text.starts_with(start))
}

/// Removes the folders of runs that are over. A link is removed without touching what it leads
/// to. Whatever is not certainly the folder of an ended run stays.
pub fn remove_leftovers(work: &Path) {
    let is_folder = |path: &Path| {
        path.symlink_metadata()
            .is_ok_and(|found| found.file_type().is_dir())
    };
    // Not a link, which could lead to folders of something else.
    if !is_folder(work) {
        return;
    }
    for entry in fs::read_dir(work).into_iter().flatten().flatten() {
        let folder = entry.path();
        let name = entry.file_name();
        if name
            .to_str()
            .and_then(|name| name.parse::<Uuid>().ok())
            .is_none()
            || (is_folder(&folder) && in_use(&folder))
        {
            continue;
        }
        if let Err(error) = remove_folder(&folder) {
            tracing::warn!(%error, "The folder of an earlier Claude run could not be removed");
        }
    }
}

/// Whether a live run holds the files in its folder.
fn in_use(folder: &Path) -> bool {
    [MCP_FILE, SETTINGS_FILE].iter().any(|name| {
        let opened = File::options()
            .read(true)
            .share_mode(0)
            .open(folder.join(name));
        opened.is_err_and(|error| error.kind() != io::ErrorKind::NotFound)
    })
}

/// Never follows a link.
fn remove_folder(folder: &Path) -> io::Result<()> {
    let removed = folder.symlink_metadata().and_then(|found| {
        if found.file_type().is_symlink() {
            fs::remove_dir(folder)
        } else {
            fs::remove_dir_all(folder)
        }
    });
    match removed {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

async fn remove_with_retries(folder: PathBuf) {
    let mut retries = REMOVAL_RETRIES.into_iter();
    loop {
        let path = folder.clone();
        let Ok(removed) = spawn_blocking(move || remove_folder(&path)).await else {
            return;
        };
        let Err(error) = removed else { return };
        let Some(wait) = retries.next() else {
            // The next start of Devpulse removes it.
            tracing::warn!(%error, "The folder of a Claude run could not be removed");
            return;
        };
        sleep(wait).await;
    }
}
