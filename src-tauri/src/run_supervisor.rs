//! Supervises one process per run, for any provider that runs as a command-line program: its
//! job, its private approval pipe, its one-time approvals, stopping it and saving what it
//! reports. What is specific to a provider comes from its [`RunAdapter`].
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs::File,
    io,
    ops::ControlFlow,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use devpulse_core::*;
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::NamedPipeServer,
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    sync::{mpsc, oneshot, watch},
    time::{Instant, sleep, sleep_until, timeout},
};
use uuid::Uuid;

use crate::{
    approval_ipc::{Answer, ApprovalEndpoint, ApprovalRequest, answer, receive},
    approval_request::Shown,
    process_job::ProcessJob,
    run_stream::{DraftText, ReadEnd, draft, is_failure, read_errors, read_lines, shorten},
};

/// How long a provider may take until its first `init` message.
pub const START_LIMIT: Duration = Duration::from_secs(60);
/// How long a provider may print nothing while no approval waits.
pub const STALL_LIMIT: Duration = Duration::from_secs(10 * 60);
/// How much activity of one run is stored, in bytes of its stored form.
const ACTIVITY_LIMIT: usize = 4 * 1024 * 1024;
/// A longer draft is no longer sent, in bytes. The complete text follows once it is written.
const DRAFT_LIMIT: usize = 64 * 1024;
/// A longer message identity is not remembered.
const MESSAGE_ID_LIMIT: usize = 200;
/// Between attempts to report what a run did or how it ended, while Devpulse cannot save it.
const REPORT_RETRY: Duration = Duration::from_secs(2);

/// The process to start for a run.
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// The whole environment. Nothing is inherited from Devpulse.
    pub env: Vec<(OsString, OsString)>,
    pub cwd: PathBuf,
    /// Written once the process exists, then closed.
    pub stdin: Vec<u8>,
    /// Kept open until the process exists.
    pub held: Vec<File>,
}

/// Why a run was not launched.
pub enum Refusal {
    /// Definite: nothing was launched. The reason is logged, so it must not contain session
    /// content or private paths.
    Failed(String),
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

/// What is known about a run. The supervisor owns every field and fills it in. While
/// [`RunAdapter::message`] reads a message, these are the facts from before that message.
#[derive(Default)]
pub struct RunFacts {
    /// The first `init` message.
    pub init: Option<Value>,
    /// The latest `result` message.
    pub result: Option<Value>,
    /// The `uuid` of each message with stored activity. A repeated one is skipped. Storing
    /// ends at the activity limit, which also bounds this.
    pub seen: HashSet<String>,
    /// Whether any output was not read, or was rejected by the adapter.
    pub unreadable: bool,
    /// Whether any request was denied. Set when the run ends. An adapter may set it earlier,
    /// for a denial that only the provider reports; the supervisor then keeps it.
    pub denied: bool,
    /// Whether the connection to the approval helper failed during a request. Set when the
    /// run ends, and kept like `denied`.
    pub bridge_lost: bool,
}

/// What is specific to one provider. It never starts, stops or approves anything itself.
#[async_trait]
pub trait RunAdapter: Send + Sync + 'static {
    fn kind(&self) -> SessionProviderKind;

    /// Prepares the run without starting it. It can be dropped at any await, and it removes
    /// what it created if it refuses.
    async fn launch(
        &self,
        session: &CodingSession,
        prompt: &str,
        pipe: &str,
    ) -> Result<LaunchSpec, Refusal>;

    /// Reads one message of the output as activity to show. An error ends the run with an
    /// unknown outcome. It is shown to the user as the reason and logged, so it must not
    /// contain session content.
    ///
    /// Activity beyond the limit for one run is not stored. Everything else always is, so an
    /// adapter must not return a state change for each message.
    fn message(
        &self,
        run: &mut RunFacts,
        message: &Value,
    ) -> Result<Vec<SessionEventPayload>, String>;

    /// Decides whether a request can be shown to the user completely. The error is the reason
    /// for denying it.
    fn present(
        &self,
        session: &CodingSession,
        request: &ApprovalRequest,
    ) -> Result<Shown, &'static str>;

    /// How the run ended, with an error to show the user if there is one. An error that the
    /// run already reported is not shown again.
    ///
    /// `stderr` is the last 8 KiB that the process and its descendants printed as errors, with
    /// invalid UTF-8 replaced. It can contain private paths and session content, so it must
    /// not be logged, and only a short part may be returned as the error.
    ///
    /// The supervisor has the last word. When it cannot vouch for the outcome, the run ends as
    /// interrupted and unknown whatever this returns, with the supervisor's own reason. There
    /// are two exceptions. For unreadable output, this error is used if this also returned
    /// interrupted and unknown. After the approval helper is lost, a failure stands if the
    /// provider's result reports one.
    fn ended(
        &self,
        facts: &RunFacts,
        code: Option<i32>,
        stderr: &str,
    ) -> (SessionState, RunOutcome, Option<String>);

    /// Called when a prepared run is over and none of its processes are left.
    fn finished(&self, _session: &CodingSession) {}

    /// Waits after the process exists, before it is told what to do. For test scenarios.
    async fn before_input(&self) {}

    /// Whether to serve another request after an exchange. For test scenarios.
    fn keep_serving(&self) -> bool {
        true
    }
}

pub struct SupervisorConfig {
    pub approval_deadline: Duration,
    /// How long ended processes may take to be confirmed gone.
    pub exit_limit: Duration,
    /// From the start of the process to its `init` message.
    pub start_limit: Duration,
    /// Without a line of output after that. A waiting approval does not count.
    pub stall_limit: Duration,
    /// Receives text while it is written. A draft is lost when this is full.
    pub drafts: Option<mpsc::Sender<RunDraft>>,
}

/// The text of one block so far, which replaces the draft before it. Never stored or logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunDraft {
    pub project_id: Uuid,
    pub session_id: Uuid,
    pub run_id: Uuid,
    /// The provider's ID. Every block of a message has the same one.
    pub message_id: String,
    pub text: String,
}

/// Something a run did by itself. The run waits until `recorded` says whether it was stored.
pub type Reports = mpsc::Receiver<RunReport>;

pub struct SupervisedProvider<A: RunAdapter>(Arc<Supervisor<A>>);

struct Supervisor<A> {
    adapter: A,
    config: SupervisorConfig,
    reports: mpsc::Sender<RunReport>,
    /// The runs whose processes are not confirmed gone, by session.
    runs: Mutex<HashMap<Uuid, Arc<Run>>>,
}

struct Run {
    id: Uuid,
    session_id: Uuid,
    project_id: Uuid,
    /// As it was when the run started.
    session: CodingSession,
    job: ProcessJob,
    pending: Mutex<Option<Pending>>,
    pace: Pace,
    denied: AtomicBool,
    bridge_lost: AtomicBool,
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

/// The time limit that a run passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overdue {
    Start,
    Stall,
}

/// Whether a run makes progress in time.
pub struct Pace {
    began: Instant,
    now: watch::Sender<Progress>,
}

#[derive(Clone, Copy)]
struct Progress {
    started: bool,
    /// An approval waits for the user.
    waiting: bool,
    /// When the current silence began.
    since: Instant,
}

/// Pauses the silence until it is dropped.
pub struct ApprovalWait<'a>(&'a Pace);

impl Drop for ApprovalWait<'_> {
    fn drop(&mut self) {
        self.0.now.send_modify(|now| {
            now.waiting = false;
            now.since = Instant::now();
        });
    }
}

impl Pace {
    #[allow(clippy::new_without_default)] // It starts a clock.
    pub fn new() -> Self {
        let began = Instant::now();
        let now = Progress {
            started: false,
            waiting: false,
            since: began,
        };
        Self {
            began,
            now: watch::Sender::new(now),
        }
    }

    pub fn started(&self) {
        self.now.send_modify(|now| now.started = true);
    }

    pub fn output(&self) {
        self.now.send_modify(|now| now.since = Instant::now());
    }

    pub fn waiting(&self) -> ApprovalWait<'_> {
        self.now.send_modify(|now| now.waiting = true);
        ApprovalWait(self)
    }

    /// Returns once a limit is passed.
    pub async fn overdue(&self, start_limit: Duration, stall_limit: Duration) -> Overdue {
        let mut changes = self.now.subscribe();
        loop {
            let now = *changes.borrow_and_update();
            let (limit, deadline) = if !now.started {
                (Overdue::Start, Some(self.began + start_limit))
            } else if now.waiting {
                (Overdue::Stall, None)
            } else {
                (Overdue::Stall, Some(now.since + stall_limit))
            };
            let passed = async {
                match deadline {
                    Some(deadline) => sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                // The sender lives in `self`, so this cannot fail.
                _ = changes.changed() => {}
                () = passed => return limit,
            }
        }
    }
}

/// Why Devpulse cannot vouch for how a run ended.
#[derive(Debug)]
enum Doubt {
    Unreadable,
    /// The adapter's reason.
    Rejected(String),
    TooLong,
    Overdue(Overdue),
    Approval,
    HelperLost,
}

impl Doubt {
    fn text(&self) -> &str {
        match self {
            Self::Unreadable => {
                "Part of this run's output could not be read, so its outcome is unknown."
            }
            Self::Rejected(reason) if !reason.trim().is_empty() => reason,
            Self::Rejected(_) => {
                "Devpulse ended this run because of what it reported. Its outcome is unknown."
            }
            Self::TooLong => {
                "Devpulse ended this run because it printed a line that was too long. Its outcome is unknown."
            }
            Self::Overdue(Overdue::Start) => {
                "Devpulse ended this run because it did not start in time. Its outcome is unknown."
            }
            Self::Overdue(Overdue::Stall) => {
                "Devpulse ended this run because it printed nothing for too long. Its outcome is unknown."
            }
            Self::Approval => {
                "Devpulse could not confirm an approval with this run, so its outcome is unknown."
            }
            Self::HelperLost => {
                "The approval helper stopped during this run, so its outcome is unknown."
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn state(state: SessionState, outcome: RunOutcome) -> SessionEventPayload {
    SessionEventPayload::StateChanged { state, outcome }
}

/// Names the provider in the log.
fn label(kind: SessionProviderKind) -> &'static str {
    match kind {
        SessionProviderKind::Simulation => "Simulated",
        SessionProviderKind::Claude => "Claude",
    }
}

impl<A: RunAdapter> SupervisedProvider<A> {
    pub fn with_adapter(adapter: A, config: SupervisorConfig) -> (Self, Reports) {
        let (reports, receiver) = mpsc::channel(16);
        let supervisor = Supervisor {
            adapter,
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
        if lock(&self.0.runs).contains_key(&session.id) {
            return Err(SessionError::Conflict);
        }
        let (endpoint, spec) = match self.prepare(session, &prompt).await {
            Ok(prepared) => prepared,
            Err(Refusal::Failed(reason)) => return Ok(self.not_started(&reason)),
        };
        let spawned = {
            let mut runs = lock(&self.0.runs);
            // Another start may have launched this session while this one was prepared.
            match runs.get(&session.id) {
                Some(live) => Err(live.id),
                None => Ok(self.0.spawn(&mut runs, session, &spec, &endpoint)),
            }
        };
        // Before `finished`, which could not remove files that are still open.
        drop(spec.held);
        let (run, mut input) = match spawned {
            Ok(Ok(spawned)) => spawned,
            Ok(Err(error)) => {
                self.0.adapter.finished(session);
                return Ok(self.not_started(&error.to_string()));
            }
            Err(live) => {
                // What the live run uses must stay.
                if live != session.run_id {
                    self.0.adapter.finished(session);
                }
                return Err(SessionError::Conflict);
            }
        };
        let mut unfinished = Unfinished(Some(&run));
        self.0.adapter.before_input().await;
        input.write_all(&spec.stdin).await.map_err(|error| {
            let provider = label(self.0.adapter.kind());
            tracing::warn!(%error, "{provider} session not started: its process did not listen");
            SessionError::Unavailable
        })?;
        unfinished.0 = None;
        Ok(vec![state(SessionState::Running, RunOutcome::None)])
    }

    /// Everything that can be done before the process exists.
    async fn prepare(
        &self,
        session: &CodingSession,
        prompt: &str,
    ) -> Result<(ApprovalEndpoint, LaunchSpec), Refusal> {
        let endpoint = ApprovalEndpoint::random()?;
        let adapter = &self.0.adapter;
        let spec = adapter
            .launch(session, prompt, endpoint.pipe_name())
            .await?;
        Ok((endpoint, spec))
    }

    /// No process is left, so this is a definite failure and not an unknown outcome.
    fn not_started(&self, error: &str) -> Vec<SessionEventPayload> {
        let provider = label(self.0.adapter.kind());
        tracing::warn!(%error, "{provider} session not started");
        vec![state(SessionState::Failed, RunOutcome::Failed)]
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
            if !run.job.wait_empty(self.0.config.exit_limit).await {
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

impl<A: RunAdapter> Drop for SupervisedProvider<A> {
    fn drop(&mut self) {
        for run in lock(&self.0.runs).values() {
            run.job.terminate();
        }
    }
}

#[async_trait]
impl<A: RunAdapter> SessionProvider for SupervisedProvider<A> {
    fn kind(&self) -> SessionProviderKind {
        self.0.adapter.kind()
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

/// Queues what a run reports, and limits its activity. Never waits for it to be saved, because
/// a process whose output is not read stops.
struct Activity {
    unsaved: Unsaved,
    /// How many more bytes are stored.
    left: usize,
    full: bool,
    /// The activity of the last result, if it came after the limit. Stored when the run ends.
    late_result: Vec<SessionEventPayload>,
    last_error: Option<String>,
}

impl Activity {
    /// Returns whether anything was queued.
    fn add(&mut self, shown: Vec<SessionEventPayload>, is_result: bool) -> bool {
        if is_result {
            self.late_result.clear();
        }
        let mut stored = vec![];
        for payload in shown {
            let size = activity_size(&payload);
            let fits = size == 0 || (!self.full && size <= self.left);
            if (fits || is_result)
                && let SessionEventPayload::ErrorReported { message } = &payload
            {
                self.last_error = Some(message.clone());
            }
            if fits {
                self.left -= size;
                stored.push(payload);
                continue;
            }
            if !self.full {
                self.full = true;
                stored.push(SessionEventPayload::ErrorReported {
                    message:
                        "This run printed more than Devpulse keeps. Later output is not shown."
                            .into(),
                });
            }
            if is_result {
                self.late_result.push(payload);
            }
        }
        let added = !stored.is_empty();
        if added {
            let _ = self.unsaved.send(stored);
        }
        added
    }

    /// Queues the end of the run, with an error unless the run already reported the same one.
    /// The error always fits a stored event, because it is saved together with the end.
    fn end(self, error: Option<String>, ended: SessionEventPayload) {
        if !self.late_result.is_empty() {
            let _ = self.unsaved.send(self.late_result);
        }
        let error = error.map(|message| match message.trim() {
            "" => "This run ended with an error.".into(),
            _ => shorten(&message, ERROR_TEXT_LIMIT),
        });
        let error = error.filter(|message| self.last_error.as_ref() != Some(message));
        let error = error.map(|message| SessionEventPayload::ErrorReported { message });
        let _ = self
            .unsaved
            .send(error.into_iter().chain([ended]).collect());
    }
}

/// What activity counts towards the limit. Anything else is always stored and counts nothing.
fn activity_size(payload: &SessionEventPayload) -> usize {
    use SessionEventPayload::*;
    match payload {
        OutputAdded { .. }
        | ToolStarted { .. }
        | ToolFinished { .. }
        | UsageReported { .. }
        | ErrorReported { .. } => serde_json::to_vec(payload).map_or(usize::MAX, |json| json.len()),
        _ => 0,
    }
}

/// Sends text while it is written, without ever waiting for it to be taken.
struct Drafts {
    sender: Option<mpsc::Sender<RunDraft>>,
    message_id: String,
    text: String,
}

impl Drafts {
    fn add(&mut self, run: &Run, part: DraftText) {
        let Some(sender) = &self.sender else { return };
        match part {
            DraftText::MessageStarted(id) => {
                self.message_id = id;
                self.text.clear();
            }
            DraftText::BlockStarted => self.text.clear(),
            DraftText::Added(text) => {
                if self.message_id.is_empty() || self.text.len() > DRAFT_LIMIT {
                    return;
                }
                self.text.push_str(&text);
                if self.text.len() > DRAFT_LIMIT {
                    return;
                }
                let _ = sender.try_send(RunDraft {
                    project_id: run.project_id,
                    session_id: run.session_id,
                    run_id: run.id,
                    message_id: self.message_id.clone(),
                    text: self.text.clone(),
                });
            }
        }
    }
}

/// Follows what one run prints.
struct Follower<'a, A> {
    adapter: &'a A,
    run: &'a Run,
    facts: RunFacts,
    activity: Activity,
    drafts: Drafts,
    doubt: Option<Doubt>,
}

impl<A: RunAdapter> Follower<'_, A> {
    /// Reads the output until it ends or the run must end.
    async fn follow(&mut self, output: ChildStdout) {
        let doubt = match read_lines(output, |line| self.line(line)).await {
            ReadEnd::Complete => return,
            // Set together with the reason.
            ReadEnd::Stopped => self.doubt.take().unwrap_or(Doubt::Rejected(String::new())),
            ReadEnd::TooLong => Doubt::TooLong,
            ReadEnd::Failed => Doubt::Unreadable,
        };
        self.facts.unreadable = true;
        self.doubt = Some(doubt);
        self.run.job.terminate();
    }

    fn line(&mut self, line: &[u8]) -> ControlFlow<()> {
        self.run.pace.output();
        if line.trim_ascii().is_empty() {
            return ControlFlow::Continue(());
        }
        let Ok(message) = serde_json::from_slice::<Value>(line) else {
            // What follows can still be shown.
            self.facts.unreadable = true;
            self.doubt = Some(Doubt::Unreadable);
            return ControlFlow::Continue(());
        };
        if let Some(part) = draft(&message).filter(|_| !self.activity.full) {
            self.drafts.add(self.run, part);
        }
        let id = message["uuid"].as_str();
        let id = id.filter(|id| !id.is_empty() && id.len() <= MESSAGE_ID_LIMIT);
        if id.is_some_and(|id| self.facts.seen.contains(id)) {
            return ControlFlow::Continue(());
        }
        let shown = match self.adapter.message(&mut self.facts, &message) {
            Ok(shown) => shown,
            Err(error) => {
                let provider = label(self.adapter.kind());
                tracing::warn!(%error, "{provider} session ended by Devpulse");
                self.doubt = Some(Doubt::Rejected(error));
                return ControlFlow::Break(());
            }
        };
        let is_result = message["type"] == "result";
        if self.activity.add(shown, is_result)
            && let Some(id) = id
        {
            self.facts.seen.insert(id.into());
        }
        if is_result {
            self.facts.result = Some(message);
        } else if message["type"] == "system" && message["subtype"] == "init" {
            self.run.pace.started();
            self.facts.init.get_or_insert(message);
        }
        ControlFlow::Continue(())
    }
}

/// How a run ended for the user. A doubt overrides what the adapter made of it, except for a
/// failure that the provider reported after its helper was lost: that does not claim that
/// anything was completed.
fn settle(
    ended: (SessionState, RunOutcome, Option<String>),
    doubt: Option<Doubt>,
    provider_failed: bool,
) -> (SessionState, RunOutcome, Option<String>) {
    let text = match (doubt, ended) {
        (None, ended) => return ended,
        (Some(Doubt::HelperLost), ended) if provider_failed && ended.1 == RunOutcome::Failed => {
            return ended;
        }
        // The adapter can know better what was wrong with the output, unless it took the run
        // for finished.
        (Some(Doubt::Unreadable), (SessionState::Interrupted, RunOutcome::Unknown, Some(text))) => {
            text
        }
        (Some(doubt), _) => doubt.text().into(),
    };
    (SessionState::Interrupted, RunOutcome::Unknown, Some(text))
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

impl<A: RunAdapter> Supervisor<A> {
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
    /// caller holds `runs`, so no other start can come between.
    fn spawn(
        self: &Arc<Self>,
        runs: &mut HashMap<Uuid, Arc<Run>>,
        session: &CodingSession,
        spec: &LaunchSpec,
        endpoint: &ApprovalEndpoint,
    ) -> io::Result<(Arc<Run>, ChildStdin)> {
        let pipe = endpoint.listen()?;
        let job = ProcessJob::new()?;
        // On an error below, the child is killed when it is dropped.
        let mut child = job.spawn(command(spec))?;
        let input = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let output = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let errors = child.stderr.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let run = Arc::new(Run {
            id: session.run_id,
            session_id: session.id,
            project_id: session.project_id,
            session: session.clone(),
            job,
            pending: Mutex::default(),
            pace: Pace::new(),
            denied: AtomicBool::new(false),
            bridge_lost: AtomicBool::new(false),
            uncertain: AtomicBool::new(false),
            over: watch::Sender::new(false),
        });
        runs.insert(session.id, run.clone());
        tokio::spawn(
            self.clone()
                .supervise(run.clone(), child, output, errors, pipe),
        );
        Ok((run, input))
    }

    async fn supervise(
        self: Arc<Self>,
        run: Arc<Run>,
        mut child: Child,
        output: ChildStdout,
        errors: ChildStderr,
        pipe: NamedPipeServer,
    ) {
        let mut serving = tokio::spawn(self.clone().serve(run.clone(), pipe));
        // Everything the run reports is saved in order. What waits is limited by ACTIVITY_LIMIT.
        let (unsaved, waiting) = mpsc::unbounded_channel();
        tokio::spawn(self.clone().save(run.clone(), waiting));
        let mut follower = Follower {
            adapter: &self.adapter,
            run: &run,
            facts: RunFacts::default(),
            activity: Activity {
                unsaved,
                left: ACTIVITY_LIMIT,
                full: false,
                late_result: vec![],
                last_error: None,
            },
            drafts: Drafts {
                sender: self.config.drafts.clone(),
                message_id: String::new(),
                text: String::new(),
            },
            doubt: None,
        };
        let (overdue, stderr, status) = {
            let process = async {
                tokio::join!(follower.follow(output), read_errors(errors), async {
                    let status = child.wait().await;
                    // Descendants must not outlive the run, and can hold its output open.
                    run.job.terminate();
                    status
                })
            };
            tokio::pin!(process);
            let limits = &self.config;
            tokio::select! {
                // First, so that a process that never stops printing cannot delay it.
                biased;
                overdue = run.pace.overdue(limits.start_limit, limits.stall_limit) => {
                    run.job.terminate();
                    let ((), stderr, status) = process.await;
                    (Some(Doubt::Overdue(overdue)), stderr, status)
                }
                ((), stderr, status) = &mut process => (None, stderr, status),
            }
        };
        let gone = run.job.wait_empty(self.config.exit_limit).await;
        run.over.send_replace(true);
        if timeout(self.config.exit_limit, &mut serving).await.is_err() {
            // A request may still be open, and nobody will answer it.
            run.bridge_lost.store(true, Ordering::Release);
            serving.abort();
        }
        let Follower {
            mut facts,
            activity,
            doubt,
            ..
        } = follower;
        let uncertain = run.uncertain.load(Ordering::Acquire);
        let helper_lost = run.bridge_lost.load(Ordering::Acquire);
        let doubt = overdue
            .or(doubt)
            .or(uncertain.then_some(Doubt::Approval))
            .or(helper_lost.then_some(Doubt::HelperLost));
        if let Some(doubt) = &doubt {
            let provider = label(self.adapter.kind());
            tracing::warn!(
                ?doubt,
                "Devpulse cannot vouch for how a {provider} session ended"
            );
        }
        let (ended, outcome, error) = if gone {
            self.forget(&run);
            let code = status.ok().and_then(|status| status.code());
            facts.denied |= run.denied.load(Ordering::Acquire);
            facts.bridge_lost |= helper_lost;
            let ended = self.adapter.ended(&facts, code, &stderr);
            self.adapter.finished(&run.session);
            let provider_failed = facts.result.as_ref().is_some_and(is_failure);
            settle(ended, doubt, provider_failed)
        } else {
            let error = doubt.map(|doubt| doubt.text().into());
            (SessionState::Unknown, RunOutcome::Unknown, error)
        };
        // Nothing else reports the end, so an unsaved one would leave the session active. Any
        // other refusal is final: the user has already stopped the run, whose outcome then
        // stands, or Devpulse is closing.
        activity.end(error, state(ended, outcome));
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
            if !self.adapter.keep_serving() {
                return;
            }
            if pipe.disconnect().is_err() {
                return;
            }
        }
    }

    async fn exchange(&self, run: &Run, pipe: &mut NamedPipeServer, seen: &mut HashSet<String>) {
        let Ok(request) = receive(pipe, run.id).await else {
            run.bridge_lost.store(true, Ordering::Release);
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
            self.adapter.present(&run.session, &request)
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
        let _waiting = run.pace.waiting();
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
            _ = pipe.read_u8() => {
                run.bridge_lost.store(true, Ordering::Release);
                WithdrawnReason::ConnectionLost
            }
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
    if !answer(pipe, run.id, Answer::Deny(reason.into())).await {
        run.bridge_lost.store(true, Ordering::Release);
    }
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

fn command(spec: &LaunchSpec) -> Command {
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .env_clear()
        .envs(spec.env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}
