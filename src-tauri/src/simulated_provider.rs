//! Runs the local simulator the way a real command-line provider would run: one supervised
//! process per run, which must ask Devpulse before it changes anything. The simulator works
//! in a private folder, never in the project, and contacts no service.
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use devpulse_core::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::windows::named_pipe::NamedPipeServer,
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{mpsc, oneshot, watch},
    time::{sleep, timeout},
};
use uuid::Uuid;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::{
    approval_ipc::{Answer, ApprovalEndpoint, answer, receive},
    approval_request::present,
    process_job::ProcessJob,
    run_stream::activity,
};

pub const SIMULATED_FILE: &str = "example.txt";
pub const SIMULATED_CONTENT: &str = "status: draft\n";
pub const TALKATIVE_LINES: usize = 200;
/// Below the 30 minutes after which Claude's documentation says an idle tool call ends.
const APPROVAL_DEADLINE: Duration = Duration::from_secs(25 * 60);
const EXIT_LIMIT: Duration = Duration::from_secs(2);
const OUTPUT_LIMIT: usize = 256 * 1024;
/// Between attempts to report what a run did or how it ended, while Devpulse cannot save it.
const REPORT_RETRY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scenario {
    Normal,
    /// Repeats a request ID for a different change.
    DuplicateRequest,
    CrashWhileWaiting,
    /// The helper disappears while a request waits.
    HelperLost,
    /// Never asks and never ends.
    Stall,
    MalformedRequest,
    OversizedRequest,
    ShellTool,
    /// Reads the answer to its request but never confirms it, then reports success.
    UnconfirmedAnswer,
    /// Devpulse stops serving approvals after the first answer.
    ServingLost,
    /// Prints more than a pipe holds, then ends without asking.
    Talkative,
    /// The provider call waits before anything is launched.
    HangStart,
    /// The provider call waits after the process exists, before it is told what to do.
    HangLaunch,
}

/// Sent to the simulator on standard input, so nothing appears in its arguments.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    pub helper: PathBuf,
    pub pipe: String,
    pub run_id: Uuid,
    pub scenario: Scenario,
    pub prompt: String,
}

pub struct SimulationConfig {
    pub simulator: PathBuf,
    pub helper: PathBuf,
    /// Holds one private folder for each run.
    pub work: PathBuf,
    pub scenario: Scenario,
    pub approval_deadline: Duration,
}

impl SimulationConfig {
    /// Uses the programs installed beside this one.
    pub fn installed(work: PathBuf) -> io::Result<Self> {
        let programs = std::env::current_exe()?;
        let program = |name: &str| programs.with_file_name(name);
        Ok(Self {
            simulator: program("devpulse-simulated-provider.exe"),
            helper: program("devpulse-approvals.exe"),
            work,
            scenario: chosen_scenario().unwrap_or(Scenario::Normal),
            approval_deadline: APPROVAL_DEADLINE,
        })
    }
}

/// For manual checks: only in a debug build that also uses an isolated data folder.
fn chosen_scenario() -> Option<Scenario> {
    if !cfg!(debug_assertions) || std::env::var_os("DEVPULSE_DATA_DIR").is_none() {
        return None;
    }
    let name = std::env::var("DEVPULSE_SIMULATION_SCENARIO").ok()?;
    serde_json::from_value(Value::String(name)).ok()
}

/// Something a run did by itself. The run waits until `recorded` says whether it was stored.
pub type Reports = mpsc::Receiver<RunReport>;

pub struct SimulatedProvider(Arc<Supervisor>);

struct Supervisor {
    config: SimulationConfig,
    reports: mpsc::Sender<RunReport>,
    /// The runs whose processes are not confirmed gone, by session.
    runs: Mutex<HashMap<Uuid, Arc<Run>>>,
}

struct Run {
    id: Uuid,
    session_id: Uuid,
    project_id: Uuid,
    job: ProcessJob,
    pending: Mutex<Option<Pending>>,
    denied: AtomicBool,
    /// Set when an approval may have ended differently for Devpulse and the provider. What
    /// the provider reports afterwards cannot be trusted.
    uncertain: AtomicBool,
    over: watch::Sender<bool>,
}

/// The one request that waits for the user. Whoever takes it decides how it ends.
struct Pending {
    approval_id: Uuid,
    decide: oneshot::Sender<(Decision, oneshot::Sender<bool>)>,
}

/// Ends the processes unless the start completed, so dropping a start cannot orphan them.
struct Unfinished<'a>(Option<&'a Run>);

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if let Some(run) = self.0 {
            run.job.terminate();
        }
    }
}

/// Ends the run if approvals stop being served while its processes still live.
struct Serving<'a>(&'a Run);

impl Drop for Serving<'_> {
    fn drop(&mut self) {
        if !*self.0.over.borrow() {
            self.0.uncertain.store(true, Ordering::Release);
            self.0.job.terminate();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn state(state: SessionState, outcome: RunOutcome) -> SessionEventPayload {
    SessionEventPayload::StateChanged { state, outcome }
}

impl SimulatedProvider {
    pub fn new(config: SimulationConfig) -> (Self, Reports) {
        let (reports, receiver) = mpsc::channel(16);
        let supervisor = Supervisor {
            config,
            reports,
            runs: Mutex::default(),
        };
        (Self(Arc::new(supervisor)), receiver)
    }

    /// How many processes the unfinished runs have.
    pub fn processes(&self) -> io::Result<u32> {
        lock(&self.0.runs)
            .values()
            .map(|run| run.job.active())
            .sum()
    }

    async fn launch(
        &self,
        session: &CodingSession,
        prompt: String,
    ) -> Result<Vec<SessionEventPayload>, SessionError> {
        if self.0.config.scenario == Scenario::HangStart {
            return std::future::pending().await;
        }
        if lock(&self.0.runs).contains_key(&session.id) {
            return Err(SessionError::Conflict);
        }
        let (run, mut input, pipe) = match self.0.spawn(session) {
            Ok(spawned) => spawned,
            Err(error) => {
                tracing::warn!(%error, "Simulated session not started");
                // No process is left, so this is a definite failure and not an unknown outcome.
                return Ok(vec![state(SessionState::Failed, RunOutcome::Failed)]);
            }
        };
        let mut unfinished = Unfinished(Some(&run));
        let mut launch = serde_json::to_vec(&Launch {
            helper: self.0.config.helper.clone(),
            pipe,
            run_id: run.id,
            scenario: self.0.config.scenario,
            prompt,
        })
        .map_err(|_| SessionError::InvalidInput)?;
        launch.push(b'\n');
        if self.0.config.scenario == Scenario::HangLaunch {
            std::future::pending::<()>().await;
        }
        input.write_all(&launch).await.map_err(|error| {
            tracing::warn!(%error, "Simulated session not started: the simulator did not listen");
            SessionError::Unavailable
        })?;
        unfinished.0 = None;
        Ok(vec![state(SessionState::Running, RunOutcome::None)])
    }

    /// Succeeds only once the helper confirmed that it read the decision.
    async fn deliver(
        &self,
        operation: &SessionOperation,
        approval_id: Uuid,
        decision: Decision,
    ) -> Result<Vec<SessionEventPayload>, SessionError> {
        let run = self.0.run(operation).ok_or(SessionError::Conflict)?;
        let pending = run
            .take_pending(approval_id)
            .ok_or(SessionError::Conflict)?;
        let (delivered, confirmation) = oneshot::channel();
        pending
            .decide
            .send((decision.clone(), delivered))
            .map_err(|_| SessionError::Unavailable)?;
        if confirmation.await != Ok(true) {
            return Err(SessionError::Unavailable);
        }
        Ok(vec![
            SessionEventPayload::ApprovalResolved {
                approval_id,
                decision,
            },
            state(SessionState::Running, RunOutcome::None),
        ])
    }

    async fn stop(
        &self,
        operation: &SessionOperation,
    ) -> Result<Vec<SessionEventPayload>, SessionError> {
        if let Some(run) = self.0.run(operation) {
            // Dropping the request denies it before the processes end.
            lock(&run.pending).take();
            run.job.terminate();
            if !run.job.wait_empty(EXIT_LIMIT).await {
                return Err(SessionError::Unavailable);
            }
            self.0.forget(&run);
        }
        Ok(vec![state(
            SessionState::Interrupted,
            RunOutcome::Cancelled,
        )])
    }
}

impl Drop for SimulatedProvider {
    fn drop(&mut self) {
        for run in lock(&self.0.runs).values() {
            run.job.terminate();
        }
    }
}

#[async_trait]
impl SessionProvider for SimulatedProvider {
    fn kind(&self) -> SessionProviderKind {
        SessionProviderKind::Simulation
    }

    async fn dispatch(
        &self,
        operation: SessionOperation,
        session: CodingSession,
    ) -> Result<Vec<ProviderEvent>, SessionError> {
        let payloads = match operation.kind.clone() {
            CommandKind::Start { prompt } | CommandKind::Resume { prompt } => {
                self.launch(&session, prompt).await?
            }
            CommandKind::Reply {
                approval_id,
                decision,
                ..
            } => self.deliver(&operation, approval_id, decision).await?,
            CommandKind::Stop => self.stop(&operation).await?,
        };
        Ok(events(session.id, session.run_id, payloads))
    }

    async fn inspect(
        &self,
        _: SessionOperation,
        _: CodingSession,
    ) -> Result<ProviderTruth, SessionError> {
        Ok(ProviderTruth {
            status: TruthStatus::Unknown,
            events: vec![],
        })
    }

    async fn inspect_session(&self, session: CodingSession) -> Result<ProviderTruth, SessionError> {
        let live = lock(&self.0.runs)
            .get(&session.id)
            .is_some_and(|run| run.id == session.run_id);
        Ok(ProviderTruth {
            status: if live {
                TruthStatus::Applied
            } else {
                TruthStatus::PermissionUnavailable
            },
            events: vec![],
        })
    }

    fn permissions_durable(&self) -> bool {
        false
    }
}

fn events(
    session_id: Uuid,
    run_id: Uuid,
    payloads: Vec<SessionEventPayload>,
) -> Vec<ProviderEvent> {
    payloads
        .into_iter()
        .map(|payload| ProviderEvent {
            id: Uuid::new_v4(),
            session_id,
            run_id,
            payload,
        })
        .collect()
}

type Unsaved = mpsc::UnboundedSender<Vec<SessionEventPayload>>;
type Waiting = mpsc::UnboundedReceiver<Vec<SessionEventPayload>>;

/// Queues activity as it is printed. Never waits for it to be saved, because a process whose
/// output is not read stops. Returns everything the process printed, or nothing if it was too
/// much or could not be read.
async fn follow(output: ChildStdout, unsaved: &Unsaved) -> Option<Vec<u8>> {
    let mut output = BufReader::new(output.take(OUTPUT_LIMIT as u64 + 1));
    let mut bytes = vec![];
    loop {
        let line = bytes.len();
        if output.read_until(b'\n', &mut bytes).await.ok()? == 0 {
            return Some(bytes);
        }
        if bytes.len() > OUTPUT_LIMIT {
            return None;
        }
        // An unreadable line shows nothing here and makes the outcome unknown at the end.
        let message = serde_json::from_slice::<Value>(&bytes[line..]);
        let shown = message.map(|m| activity(&m)).unwrap_or_default();
        if !shown.is_empty() {
            let _ = unsaved.send(shown);
        }
    }
}

impl Run {
    fn take_pending(&self, approval_id: Uuid) -> Option<Pending> {
        lock(&self.pending).take_if(|pending| pending.approval_id == approval_id)
    }

    async fn ended(&self) {
        // The sender lives in this run, so waiting cannot fail.
        let _ = self.over.subscribe().wait_for(|over| *over).await;
    }
}

impl Supervisor {
    fn run(&self, operation: &SessionOperation) -> Option<Arc<Run>> {
        lock(&self.runs)
            .get(&operation.session_id)
            .filter(|run| run.id == operation.run_id)
            .cloned()
    }

    fn forget(&self, run: &Run) {
        let mut runs = lock(&self.runs);
        if runs.get(&run.session_id).is_some_and(|r| r.id == run.id) {
            runs.remove(&run.session_id);
        }
    }

    /// Creates the process and its supervision in one step that cannot be interrupted. The
    /// simulator does nothing until it reads its launch line, so it joins the job first.
    fn spawn(
        self: &Arc<Self>,
        session: &CodingSession,
    ) -> io::Result<(Arc<Run>, ChildStdin, String)> {
        for program in [&self.config.simulator, &self.config.helper] {
            if !program.is_file() {
                let name = program.file_name().unwrap_or_default().to_string_lossy();
                let reason = format!("{name} is missing");
                return Err(io::Error::new(io::ErrorKind::NotFound, reason));
            }
        }
        let folder = self.config.work.join(session.run_id.to_string());
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join(SIMULATED_FILE), SIMULATED_CONTENT)?;
        let endpoint = ApprovalEndpoint::random()?;
        let pipe = endpoint.listen()?;
        let job = ProcessJob::new()?;
        let mut child = command(&self.config.simulator, &folder).spawn()?;
        let process = child.raw_handle().ok_or(io::ErrorKind::BrokenPipe)?;
        // On an error the child is killed when it is dropped.
        job.assign(process)?;
        let input = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let output = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let run = Arc::new(Run {
            id: session.run_id,
            session_id: session.id,
            project_id: session.project_id,
            job,
            pending: Mutex::default(),
            denied: AtomicBool::new(false),
            uncertain: AtomicBool::new(false),
            over: watch::Sender::new(false),
        });
        lock(&self.runs).insert(session.id, run.clone());
        tokio::spawn(self.clone().supervise(run.clone(), child, output, pipe));
        Ok((run, input, endpoint.pipe_name().into()))
    }

    async fn supervise(
        self: Arc<Self>,
        run: Arc<Run>,
        mut child: Child,
        output: ChildStdout,
        pipe: NamedPipeServer,
    ) {
        let mut serving = tokio::spawn(self.clone().serve(run.clone(), pipe));
        // Everything the run reports is saved in order. What waits is limited by OUTPUT_LIMIT.
        let (unsaved, waiting) = mpsc::unbounded_channel();
        tokio::spawn(self.clone().save(run.clone(), waiting));
        let (output, status) = tokio::join!(
            async {
                let output = follow(output, &unsaved).await;
                if output.is_none() {
                    run.job.terminate();
                }
                output
            },
            async {
                let status = child.wait().await;
                // Descendants must not outlive the run, and can hold its output open.
                run.job.terminate();
                status
            }
        );
        let gone = run.job.wait_empty(EXIT_LIMIT).await;
        run.over.send_replace(true);
        if timeout(EXIT_LIMIT, &mut serving).await.is_err() {
            serving.abort();
        }
        let ended = if gone {
            self.forget(&run);
            let code = status.ok().and_then(|status| status.code());
            let trusted = !run.uncertain.load(Ordering::Acquire);
            let output = output.filter(|_| trusted);
            ended_as(code, output.as_deref(), run.denied.load(Ordering::Acquire))
        } else {
            (SessionState::Unknown, RunOutcome::Unknown)
        };
        // Nothing else reports the end, so an unsaved one would leave the session active. Any
        // other refusal is final: the user has already stopped the run, whose outcome then
        // stands, or Devpulse is closing.
        let _ = unsaved.send(vec![state(ended.0, ended.1)]);
    }

    /// Saves what a run reports, in order, until its end is saved or refused.
    async fn save(self: Arc<Self>, run: Arc<Run>, mut waiting: Waiting) {
        while let Some(payloads) = waiting.recv().await {
            let events = events(run.session_id, run.id, payloads);
            while self.send(&run, events.clone()).await == Err(SessionError::Storage) {
                sleep(REPORT_RETRY).await;
            }
        }
    }

    async fn report(
        &self,
        run: &Run,
        payloads: Vec<SessionEventPayload>,
    ) -> Result<(), SessionError> {
        self.send(run, events(run.session_id, run.id, payloads))
            .await
    }

    async fn send(&self, run: &Run, events: Vec<ProviderEvent>) -> Result<(), SessionError> {
        let (recorded, result) = oneshot::channel();
        let report = RunReport {
            project_id: run.project_id,
            session_id: run.session_id,
            run_id: run.id,
            events,
            recorded,
        };
        self.reports
            .send(report)
            .await
            .map_err(|_| SessionError::Unavailable)?;
        result.await.unwrap_or(Err(SessionError::Unavailable))
    }

    /// Answers the run's requests one at a time until its processes are gone.
    async fn serve(self: Arc<Self>, run: Arc<Run>, mut pipe: NamedPipeServer) {
        let _serving = Serving(&run);
        let mut seen = HashSet::new();
        loop {
            tokio::select! {
                connected = pipe.connect() => if connected.is_err() { return },
                () = run.ended() => return,
            }
            self.exchange(&run, &mut pipe, &mut seen).await;
            if self.config.scenario == Scenario::ServingLost {
                return;
            }
            if pipe.disconnect().is_err() {
                return;
            }
        }
    }

    async fn exchange(&self, run: &Run, pipe: &mut NamedPipeServer, seen: &mut HashSet<String>) {
        let Ok(request) = receive(pipe, run.id).await else {
            run.denied.store(true, Ordering::Release);
            return;
        };
        let id = &request.tool_use_id;
        let shown = if id.is_empty() || id.len() > 200 || !id.bytes().all(|b| b.is_ascii_graphic())
        {
            Err("Devpulse could not read this request.")
        } else if !seen.insert(id.clone()) {
            Err("This request was already made.")
        } else {
            present(&request)
        };
        let shown = match shown {
            Ok(shown) => shown,
            Err(reason) => return deny(run, pipe, reason).await,
        };
        let approval = SessionApproval {
            id: Uuid::new_v4(),
            project_id: run.project_id,
            session_id: run.session_id,
            run_id: run.id,
            revision: 1,
            provider_request_id: request.tool_use_id,
            action: shown.action,
            resources: shown.resources,
            state: ApprovalState::Pending,
        };
        let approval_id = approval.id;
        let (decide, mut decision) = oneshot::channel();
        // Before the request is visible, because an answer can follow at once.
        *lock(&run.pending) = Some(Pending {
            approval_id,
            decide,
        });
        let asked = vec![SessionEventPayload::ApprovalAsked { approval }];
        if self.report(run, asked).await.is_err() {
            run.take_pending(approval_id);
            return deny(run, pipe, "Devpulse could not ask for approval.").await;
        }
        let withdrawn = tokio::select! {
            biased;
            decided = &mut decision => return finish(run, pipe, decided).await,
            () = sleep(self.config.approval_deadline) => WithdrawnReason::Expired,
            _ = pipe.read_u8() => WithdrawnReason::ConnectionLost,
            () = run.ended() => WithdrawnReason::ConnectionLost,
        };
        if run.take_pending(approval_id).is_none() {
            // A decision or a stop took the request first.
            return finish(run, pipe, decision.await).await;
        }
        deny(run, pipe, "Nobody approved this in time.").await;
        let withdrawn = SessionEventPayload::ApprovalWithdrawn {
            approval_id,
            reason: withdrawn,
        };
        let running = state(SessionState::Running, RunOutcome::None);
        let _ = self.report(run, vec![withdrawn, running]).await;
    }
}

async fn deny(run: &Run, pipe: &mut NamedPipeServer, reason: &str) {
    run.denied.store(true, Ordering::Release);
    answer(pipe, run.id, Answer::Deny(reason.into())).await;
}

async fn finish(
    run: &Run,
    pipe: &mut NamedPipeServer,
    decided: Result<(Decision, oneshot::Sender<bool>), oneshot::error::RecvError>,
) {
    let (reply, confirm) = match decided {
        Ok((Decision::Once, confirm)) => (Answer::Allow, confirm),
        Ok((Decision::Reject, confirm)) => {
            run.denied.store(true, Ordering::Release);
            (Answer::Deny("The user denied this.".into()), confirm)
        }
        Err(_) => return deny(run, pipe, "The run was stopped.").await,
    };
    // Until the helper confirms, it may have denied what the user allowed.
    run.uncertain.store(true, Ordering::Release);
    let confirmed = answer(pipe, run.id, reply).await;
    if confirmed {
        run.uncertain.store(false, Ordering::Release);
    } else {
        run.job.terminate();
    }
    let _ = confirm.send(confirmed);
}

fn command(program: &Path, folder: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(folder)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true);
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    command
}

/// How a run ended, from its exit code and stream. Only a complete, successful result counts
/// as success; anything missing or unreadable leaves the outcome unknown.
pub fn ended_as(
    code: Option<i32>,
    output: Option<&[u8]>,
    denied: bool,
) -> (SessionState, RunOutcome) {
    let unknown = (SessionState::Interrupted, RunOutcome::Unknown);
    let Some(output) = output.and_then(|bytes| std::str::from_utf8(bytes).ok()) else {
        return unknown;
    };
    let mut result = None;
    for line in output.lines().filter(|line| !line.trim().is_empty()) {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return unknown;
        };
        if message["type"] == "result" {
            result = Some(message);
        }
    }
    let Some(result) = result else {
        return unknown;
    };
    let subtype = result["subtype"].as_str().unwrap_or_default();
    if result["is_error"] == true || subtype.starts_with("error_") {
        return (SessionState::Failed, RunOutcome::Failed);
    }
    let completed = code == Some(0)
        && subtype == "success"
        && result["is_error"] == false
        && result["terminal_reason"] == "completed";
    match (completed, denied) {
        (false, _) => unknown,
        (true, true) => (SessionState::Idle, RunOutcome::Denied),
        (true, false) => (SessionState::Idle, RunOutcome::Succeeded),
    }
}
