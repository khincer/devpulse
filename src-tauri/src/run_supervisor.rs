//! Supervises one process per run, for any provider that runs as a command-line program: its
//! job, its private approval pipe, its one-time approvals, stopping it and saving what it
//! reports. What is specific to a provider comes from its [`RunAdapter`].
use std::{
    collections::{HashMap, HashSet, hash_map},
    ffi::OsString,
    fs::File,
    io,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex, MutexGuard, Once,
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
    time::{sleep, timeout},
};
use uuid::Uuid;

use crate::{
    approval_ipc::{Answer, ApprovalEndpoint, ApprovalRequest, answer, receive},
    approval_request::Shown,
    process_job::ProcessJob,
    run_output::{Doubt, Follower, settle},
    run_stream::{is_failure, read_errors},
};
pub use crate::{
    run_output::{RunDraft, RunFacts},
    run_pace::{Overdue, Pace},
};

/// How long a provider may take until its first `init` message.
pub const START_LIMIT: Duration = Duration::from_secs(60);
/// How long a provider may print nothing while no approval waits.
pub const STALL_LIMIT: Duration = Duration::from_secs(10 * 60);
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

/// Why a run was not launched. This is definite: no process was created.
pub struct Refusal {
    /// Logged, so it must not contain session content or private paths.
    pub reason: String,
    /// Shown to the user instead of the text of [`RunAdapter::not_started`].
    pub text: Option<String>,
}

impl Refusal {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            text: None,
        }
    }
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        Self::new(error.to_string())
    }
}

/// What is specific to one provider. It never starts, stops or approves anything itself.
#[async_trait]
pub trait RunAdapter: Send + Sync + 'static {
    fn kind(&self) -> SessionProviderKind;

    /// How long a start may take, from its preparation until its prompt is written. See
    /// [`SessionProvider::launch_timeout`].
    fn launch_timeout(&self) -> Duration {
        PROVIDER_TIMEOUT
    }

    /// Prepares the run without starting it. No other start of the session is prepared at the
    /// same time. It can be dropped at any await, for example by a stop. It must then remove
    /// what it created, as it must when it refuses, because [`Self::finished`] is not called.
    async fn launch(
        &self,
        session: &CodingSession,
        prompt: &str,
        pipe: &str,
    ) -> Result<LaunchSpec, Refusal>;

    /// How a session stands after its run could not be launched, and what the user is told if
    /// the refusal does not say. An idle session can be continued, a failed one cannot.
    fn not_started(&self) -> (SessionState, Option<&'static str>) {
        (SessionState::Failed, None)
    }

    /// Reads one message of the output as activity to show. An error ends the run with an
    /// unknown outcome. It is shown to the user as the reason and logged, so it must not
    /// contain session content.
    ///
    /// Activity beyond the limit for one run is not stored. Everything else always is, so an
    /// adapter must not return a state change for each message.
    fn message(
        &self,
        session: &CodingSession,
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

    /// What the end of the run shows besides how it ended. Stored before the end. The arguments
    /// are those of [`Self::ended`].
    fn closing(
        &self,
        _session: &CodingSession,
        _facts: &RunFacts,
        _code: Option<i32>,
        _stderr: &str,
    ) -> Vec<SessionEventPayload> {
        vec![]
    }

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
        session: &CodingSession,
        facts: &RunFacts,
        code: Option<i32>,
        stderr: &str,
    ) -> (SessionState, RunOutcome, Option<String>);

    /// Called once when a prepared run is over and none of its processes are left. After a
    /// stop, that can be before [`Self::ended`].
    ///
    /// Windows can hold a folder for a moment after the process that used it was killed, so
    /// removing one can fail at first. This is called on the async runtime and must not block.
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

/// Something a run did by itself. The run waits until `recorded` says whether it was stored.
pub type Reports = mpsc::Receiver<RunReport>;

pub struct SupervisedProvider<A: RunAdapter>(Arc<Supervisor<A>>);

struct Supervisor<A> {
    adapter: A,
    config: SupervisorConfig,
    reports: mpsc::Sender<RunReport>,
    /// What occupies each session. Never locked while a process is created.
    runs: Runs,
}

type Runs = Mutex<HashMap<Uuid, Slot>>;

#[derive(Clone)]
enum Slot {
    /// A start is being prepared. It has no process yet.
    Reserved(Arc<Reserved>),
    /// A run whose processes are not confirmed gone.
    Live(Arc<Run>),
}

struct Reserved {
    run_id: Uuid,
    /// Set by a stop, which ends the preparation.
    stopped: watch::Sender<bool>,
    /// Whether the run was launched or given up.
    over: watch::Sender<bool>,
}

/// Keeps a session for one start. Unless the run is live by then, dropping it frees the session.
struct Reservation<'a> {
    runs: &'a Runs,
    session_id: Uuid,
    reserved: Arc<Reserved>,
}

impl<'a> Reservation<'a> {
    fn new(runs: &'a Runs, session: &CodingSession) -> Result<Self, SessionError> {
        let mut slots = lock(runs);
        let hash_map::Entry::Vacant(slot) = slots.entry(session.id) else {
            return Err(SessionError::Conflict);
        };
        let reserved = Arc::new(Reserved {
            run_id: session.run_id,
            stopped: watch::Sender::new(false),
            over: watch::Sender::new(false),
        });
        slot.insert(Slot::Reserved(reserved.clone()));
        Ok(Self {
            runs,
            session_id: session.id,
            reserved,
        })
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut runs = lock(self.runs);
        let own = |slot: &Slot| matches!(slot, Slot::Reserved(reserved) if Arc::ptr_eq(reserved, &self.reserved));
        if runs.get(&self.session_id).is_some_and(own) {
            runs.remove(&self.session_id);
        }
        drop(runs);
        self.reserved.over.send_replace(true);
    }
}

pub(crate) struct Run {
    pub(crate) id: Uuid,
    pub(crate) session_id: Uuid,
    pub(crate) project_id: Uuid,
    /// As it was when the run started.
    pub(crate) session: CodingSession,
    pub(crate) job: ProcessJob,
    pending: Mutex<Option<Pending>>,
    pub(crate) pace: Pace,
    denied: AtomicBool,
    bridge_lost: AtomicBool,
    /// Set when an approval may have ended differently for Devpulse and the provider. What
    /// the provider reports afterwards cannot be trusted.
    uncertain: AtomicBool,
    over: watch::Sender<bool>,
    /// Tells the adapter once that the run is finished.
    finished: Once,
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

fn cancelled() -> Vec<SessionEventPayload> {
    vec![state(SessionState::Interrupted, RunOutcome::Cancelled)]
}

fn state(state: SessionState, outcome: RunOutcome) -> SessionEventPayload {
    SessionEventPayload::StateChanged { state, outcome }
}

/// Names the provider in the log.
pub(crate) fn label(kind: SessionProviderKind) -> &'static str {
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
        self.0.live().iter().map(|run| run.job.active()).sum()
    }

    async fn launch(
        &self,
        session: &CodingSession,
        prompt: String,
    ) -> Result<Vec<SessionEventPayload>, SessionError> {
        // First, so that a start which loses never prepares, writes or removes anything.
        let reservation = Reservation::new(&self.0.runs, session)?;
        let mut stopped = reservation.reserved.stopped.subscribe();
        let prepared = tokio::select! {
            biased;
            _ = stopped.wait_for(|stopped| *stopped) => return Ok(cancelled()),
            prepared = self.prepare(session, &prompt) => prepared,
        };
        let (endpoint, spec) = match prepared {
            Ok(prepared) => prepared,
            Err(refusal) => return Ok(self.not_started(refusal)),
        };
        // Nothing can interrupt a start between here and the supervision of its process.
        let spawned = self.0.spawn(session, &spec, &endpoint);
        // Before `finished`, which could not remove files that are still open.
        drop(spec.held);
        let (run, mut input) = match spawned {
            Ok(spawned) => spawned,
            Err(error) => {
                self.0.adapter.finished(session);
                return Ok(self.not_started(error.into()));
            }
        };
        // A stop that waited for this now finds the run.
        drop(reservation);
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
    fn not_started(&self, refusal: Refusal) -> Vec<SessionEventPayload> {
        let provider = label(self.0.adapter.kind());
        tracing::warn!(reason = %refusal.reason, "{provider} session not started");
        let (stands, text) = self.0.adapter.not_started();
        let text = refusal.text.or(text.map(Into::into));
        let error = text.map(|message| SessionEventPayload::ErrorReported { message });
        let ended = state(stands, RunOutcome::Failed);
        error.into_iter().chain([ended]).collect()
    }

    /// Succeeds only once the helper confirmed that it read the decision.
    async fn deliver(
        &self,
        operation: &SessionOperation,
        approval_id: Uuid,
        decision: Decision,
    ) -> Result<Vec<SessionEventPayload>, SessionError> {
        let slot = self.0.slot(operation.session_id, operation.run_id);
        let Some(Slot::Live(run)) = slot else {
            return Err(SessionError::Conflict);
        };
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
        loop {
            let run = match self.0.slot(operation.session_id, operation.run_id) {
                None => return Ok(cancelled()),
                Some(Slot::Live(run)) => run,
                Some(Slot::Reserved(reserved)) => {
                    reserved.stopped.send_replace(true);
                    let mut over = reserved.over.subscribe();
                    let over = timeout(self.0.config.exit_limit, over.wait_for(|over| *over));
                    if over.await.is_err() {
                        return Err(SessionError::Unavailable);
                    }
                    // Its process may have been created just before.
                    continue;
                }
            };
            // Dropping the request denies it before the processes end.
            lock(&run.pending).take();
            run.job.terminate();
            if !run.job.wait_empty(self.0.config.exit_limit).await {
                return Err(SessionError::Unavailable);
            }
            self.0.finish(&run);
            return Ok(cancelled());
        }
    }
}

impl<A: RunAdapter> Drop for SupervisedProvider<A> {
    fn drop(&mut self) {
        for run in self.0.live() {
            run.job.terminate();
        }
    }
}

#[async_trait]
impl<A: RunAdapter> SessionProvider for SupervisedProvider<A> {
    fn kind(&self) -> SessionProviderKind {
        self.0.adapter.kind()
    }

    fn launch_timeout(&self) -> Duration {
        self.0.adapter.launch_timeout()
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
        // A start that is being prepared goes on, so its session stands as it is stored.
        let live = self.0.slot(session.id, session.run_id).is_some();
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

pub(crate) type Unsaved = mpsc::UnboundedSender<Vec<SessionEventPayload>>;
type Waiting = mpsc::UnboundedReceiver<Vec<SessionEventPayload>>;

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
    /// What occupies the session, if it belongs to this run.
    fn slot(&self, session_id: Uuid, run_id: Uuid) -> Option<Slot> {
        let slot = lock(&self.runs).get(&session_id).cloned()?;
        let occupant = match &slot {
            Slot::Reserved(reserved) => reserved.run_id,
            Slot::Live(run) => run.id,
        };
        (occupant == run_id).then_some(slot)
    }

    fn live(&self) -> Vec<Arc<Run>> {
        let live = |slot: &Slot| match slot {
            Slot::Live(run) => Some(run.clone()),
            Slot::Reserved(_) => None,
        };
        lock(&self.runs).values().filter_map(live).collect()
    }

    /// Releases everything of a run without processes. The session comes last, so that its
    /// next run finds the rest released.
    fn finish(&self, run: &Run) {
        // A second caller waits here until the first is done.
        run.finished
            .call_once(|| self.adapter.finished(&run.session));
        let mut runs = lock(&self.runs);
        if matches!(runs.get(&run.session_id), Some(Slot::Live(live)) if live.id == run.id) {
            runs.remove(&run.session_id);
        }
    }

    /// Creates the process and its supervision in one step that cannot be interrupted. The
    /// session is reserved, so no other start can come between.
    fn spawn(
        self: &Arc<Self>,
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
            finished: Once::new(),
        });
        // Takes the place of the reservation. Before supervision, which removes it again.
        lock(&self.runs).insert(session.id, Slot::Live(run.clone()));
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
        let drafts = self.config.drafts.clone();
        let mut follower = Follower::new(&self.adapter, &run, unsaved, drafts);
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
            serving.abort();
            // Otherwise only storage is slow: every request was answered and confirmed.
            if lock(&run.pending).is_some() {
                run.bridge_lost.store(true, Ordering::Release);
            }
        }
        let Follower {
            mut facts,
            mut activity,
            doubt,
            ..
        } = follower;
        let uncertain = run.uncertain.load(Ordering::Acquire);
        // The provider can report a loss that Devpulse did not see.
        facts.bridge_lost |= run.bridge_lost.load(Ordering::Acquire);
        let doubt = overdue
            .or(doubt)
            .or(uncertain.then_some(Doubt::Approval))
            .or(facts.bridge_lost.then_some(Doubt::HelperLost));
        if let Some(doubt) = &doubt {
            let provider = label(self.adapter.kind());
            tracing::warn!(
                ?doubt,
                "Devpulse cannot vouch for how a {provider} session ended"
            );
        }
        let (ended, outcome, error) = if gone {
            let code = status.ok().and_then(|status| status.code());
            facts.denied |= run.denied.load(Ordering::Acquire);
            let session = &run.session;
            activity.close(self.adapter.closing(session, &facts, code, &stderr));
            let ended = self.adapter.ended(session, &facts, code, &stderr);
            self.finish(&run);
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
            detail: None,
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
