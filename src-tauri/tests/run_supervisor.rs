//! What run supervision promises to any provider. A test adapter starts the real simulator.
#![cfg(windows)]
use async_trait::async_trait;
use devpulse_core::*;
use devpulse_desktop::{
    approval_ipc::ApprovalRequest,
    approval_request::Shown,
    run_slots::RunSlots,
    run_supervisor::{
        LaunchSpec, Refusal, Reports, RunAdapter, RunFacts, SupervisedProvider, SupervisorConfig,
    },
    simulated_provider::{Launch, Scenario},
};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    task::Poll,
    thread::{self, ThreadId},
    time::Duration,
};
use tokio::{
    sync::{Barrier, Notify},
    time::timeout,
};
use uuid::Uuid;

const LONG: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Calls {
    /// How many starts were prepared.
    prepared: Mutex<usize>,
    /// How many processes were created.
    created: Mutex<usize>,
    finished: Mutex<Vec<Uuid>>,
    /// How many `finished` calls have returned.
    released: Mutex<usize>,
    /// The threads that ran checks which can block.
    blocking: Mutex<Vec<ThreadId>>,
}

#[derive(Clone, Copy)]
enum Consent {
    Withdrawn,
    Unreadable,
    Stalled,
}

struct TestAdapter {
    calls: Arc<Calls>,
    folder: PathBuf,
    scenario: Scenario,
    /// Every start waits here while it is prepared.
    prepared: Arc<Barrier>,
    /// What reading any message returns.
    message: Result<(), String>,
    /// What a prepared start runs instead of the simulator.
    program: Option<PathBuf>,
    /// The text of a start that is refused.
    refuses: Option<Option<String>>,
    /// Whether a session whose run was not launched can be continued.
    resumable: bool,
    /// How long `finished` takes.
    release: Duration,
    /// Checks an approved request again. Without it, every request is denied.
    recheck: Option<Box<dyn Fn() -> bool + Send + Sync>>,
    /// What checking the consent finds, instead of finding that it is still given.
    consent: Option<Consent>,
    /// Notified when the file of an approved request is checked, which is the last check.
    rechecked: Arc<Notify>,
}

impl TestAdapter {
    fn new(calls: &Arc<Calls>, folder: &tempfile::TempDir, prepared: &Arc<Barrier>) -> Self {
        Self {
            calls: calls.clone(),
            folder: folder.path().into(),
            // It never ends by itself.
            scenario: Scenario::Stall,
            prepared: prepared.clone(),
            message: Ok(()),
            program: None,
            refuses: None,
            resumable: false,
            release: Duration::ZERO,
            recheck: None,
            consent: None,
            rechecked: Arc::default(),
        }
    }
}

#[async_trait]
impl RunAdapter for TestAdapter {
    fn kind(&self) -> SessionProviderKind {
        SessionProviderKind::Simulation
    }

    async fn launch(
        &self,
        session: &CodingSession,
        prompt: &str,
        pipe: &str,
    ) -> Result<LaunchSpec, Refusal> {
        *self.calls.prepared.lock().unwrap() += 1;
        self.prepared.wait().await;
        if let Some(text) = &self.refuses {
            let mut refusal = Refusal::new("a private reason");
            refusal.text = text.clone();
            return Err(refusal);
        }
        let mut stdin = serde_json::to_vec(&Launch {
            helper: env!("CARGO_BIN_EXE_devpulse-approvals").into(),
            pipe: pipe.into(),
            run_id: session.run_id,
            scenario: self.scenario,
            prompt: prompt.into(),
        })
        .unwrap();
        stdin.push(b'\n');
        let root = std::env::var_os("SystemRoot").unwrap();
        Ok(LaunchSpec {
            program: self
                .program
                .clone()
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_devpulse-simulated-provider").into()),
            args: vec![],
            env: vec![("SystemRoot".into(), root)],
            cwd: self.folder.clone(),
            stdin,
            held: vec![],
        })
    }

    fn message(
        &self,
        _: &CodingSession,
        _: &mut RunFacts,
        _: &Value,
    ) -> Result<Vec<SessionEventPayload>, String> {
        self.message.clone().map(|()| vec![])
    }

    fn present(
        &self,
        _: &CodingSession,
        _: &ApprovalRequest,
        _: Duration,
    ) -> Result<Shown, &'static str> {
        if self.recheck.is_none() {
            return Err("Never allowed.");
        }
        self.calls
            .blocking
            .lock()
            .unwrap()
            .push(thread::current().id());
        Ok(Shown {
            action: "Edit".into(),
            resources: vec![],
            detail: None,
            target: None,
        })
    }

    fn still_valid(&self, _: &CodingSession, _: &Shown) -> bool {
        self.calls
            .blocking
            .lock()
            .unwrap()
            .push(thread::current().id());
        self.rechecked.notify_one();
        self.recheck.as_ref().is_some_and(|check| check())
    }

    async fn still_allowed(&self, _: &CodingSession) -> Result<bool, Refusal> {
        match self.consent {
            Some(Consent::Withdrawn) => Ok(false),
            Some(Consent::Unreadable) => Err(Refusal::new("the consent could not be read")),
            Some(Consent::Stalled) => std::future::pending().await,
            // Only the request was looked at so far, and not the file again.
            None => Ok(self.calls.blocking.lock().unwrap().len() == 1),
        }
    }

    fn ended(
        &self,
        _: &CodingSession,
        facts: &RunFacts,
        _: Option<i32>,
        _: &str,
    ) -> (SessionState, RunOutcome, Option<String>) {
        let error = facts.unreadable.then(|| "unreadable".into());
        (SessionState::Interrupted, RunOutcome::Unknown, error)
    }

    fn finished(&self, session: &CodingSession) {
        self.calls.finished.lock().unwrap().push(session.run_id);
        std::thread::sleep(self.release);
        *self.calls.released.lock().unwrap() += 1;
    }

    fn not_started(&self) -> (SessionState, Option<&'static str>) {
        if self.resumable {
            (SessionState::Idle, Some("It could not be started."))
        } else {
            (SessionState::Failed, None)
        }
    }

    async fn before_input(&self) {
        *self.calls.created.lock().unwrap() += 1;
    }
}

fn session(id: Uuid) -> CodingSession {
    CodingSession {
        id,
        project_id: Uuid::new_v4(),
        run_id: Uuid::new_v4(),
        provider: SessionProviderKind::Simulation,
        external_id: None,
        root: String::new(),
        grant_generation: Uuid::new_v4(),
        revision: 1,
        state: SessionState::Starting,
        outcome: RunOutcome::None,
        conversation_started: false,
    }
}

fn operation(session: &CodingSession, kind: CommandKind) -> SessionOperation {
    SessionOperation {
        id: Uuid::new_v4(),
        project_id: session.project_id,
        session_id: session.id,
        run_id: session.run_id,
        grant_generation: session.grant_generation,
        key: Uuid::new_v4(),
        kind,
        state: CommandState::Dispatching,
    }
}

fn start() -> CommandKind {
    CommandKind::Start {
        prompt: "Explain".into(),
    }
}

fn limits() -> SupervisorConfig {
    SupervisorConfig {
        approval_deadline: LONG,
        exit_limit: Duration::from_secs(10),
        start_limit: LONG,
        stall_limit: LONG,
        drafts: None,
        slots: RunSlots::unlimited(),
    }
}

fn payloads(events: Vec<ProviderEvent>) -> Vec<SessionEventPayload> {
    events.into_iter().map(|event| event.payload).collect()
}

fn ended(state: SessionState, outcome: RunOutcome) -> SessionEventPayload {
    SessionEventPayload::StateChanged { state, outcome }
}

/// Lets a start that waits in `launch` be observed and continued.
fn halted() -> Arc<Barrier> {
    Arc::new(Barrier::new(2))
}

fn unhalted() -> Arc<Barrier> {
    Arc::new(Barrier::new(1))
}

#[tokio::test]
async fn two_starts_prepared_at_once_launch_one_run() {
    for same_run in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let calls = Arc::new(Calls::default());
        let gate = halted();
        let adapter = TestAdapter::new(&calls, &folder, &gate);
        let (provider, mut reports) = SupervisedProvider::with_adapter(adapter, limits());
        let winner = session(Uuid::new_v4());
        let mut loser = session(winner.id);
        if same_run {
            loser.run_id = winner.run_id;
        }

        let first = provider.dispatch(operation(&winner, start()), winner.clone());
        let second = async {
            let refused = provider
                .dispatch(operation(&loser, start()), loser.clone())
                .await;
            assert_eq!(refused.unwrap_err(), SessionError::Conflict);
            assert_eq!(*calls.prepared.lock().unwrap(), 1, "the loser prepared");
            assert!(calls.finished.lock().unwrap().is_empty());
            gate.wait().await;
        };
        let both = async { tokio::join!(biased; first, second) };
        timeout(LONG, both).await.unwrap().0.unwrap();

        assert_eq!(*calls.created.lock().unwrap(), 1);
        let live = provider.inspect_session(winner.clone()).await.unwrap();
        assert_eq!(live.status, TruthStatus::Applied);
        let again = provider.dispatch(operation(&loser, start()), loser.clone());
        assert_eq!(again.await.unwrap_err(), SessionError::Conflict);
        assert_eq!(*calls.prepared.lock().unwrap(), 1);

        let stop = operation(&winner, CommandKind::Stop);
        provider.dispatch(stop, winner.clone()).await.unwrap();
        assert_eq!(provider.processes().unwrap(), 0);
        // At once, so that the next run finds everything released.
        assert_eq!(*calls.finished.lock().unwrap(), [winner.run_id]);
        let report = timeout(LONG, reports.recv()).await.unwrap().unwrap();
        assert_eq!(report.run_id, winner.run_id);
        assert_eq!(*calls.finished.lock().unwrap(), [winner.run_id]);
    }
}

/// A stop and the end of the process release the run at the same time. Whichever comes second
/// must not free the session while the first is still releasing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_is_free_only_once_its_run_is_released() {
    let folder = tempfile::tempdir().unwrap();
    let calls = Arc::new(Calls::default());
    let mut adapter = TestAdapter::new(&calls, &folder, &unhalted());
    adapter.release = Duration::from_millis(700);
    let (provider, mut reports) = SupervisedProvider::with_adapter(adapter, limits());
    let session = session(Uuid::new_v4());
    let launch = provider.dispatch(operation(&session, start()), session.clone());
    launch.await.unwrap();

    // A task of its own, because `finished` blocks the one that calls it.
    let provider = Arc::new(provider);
    let (watched, watching, count) = (session.clone(), provider.clone(), calls.clone());
    let freed = tokio::spawn(async move {
        while watching
            .inspect_session(watched.clone())
            .await
            .unwrap()
            .status
            == TruthStatus::Applied
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        *count.released.lock().unwrap()
    });
    let stop = operation(&session, CommandKind::Stop);
    timeout(LONG, provider.dispatch(stop, session.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(*calls.released.lock().unwrap(), 1);
    assert_eq!(timeout(LONG, freed).await.unwrap().unwrap(), 1);
    timeout(LONG, reports.recv()).await.unwrap().unwrap();
    assert_eq!(*calls.finished.lock().unwrap(), [session.run_id]);
}

#[tokio::test]
async fn a_cancelled_preparation_frees_the_session() {
    let folder = tempfile::tempdir().unwrap();
    let calls = Arc::new(Calls::default());
    let gate = halted();
    let adapter = TestAdapter::new(&calls, &folder, &gate);
    let (provider, _reports) = SupervisedProvider::with_adapter(adapter, limits());
    let session = session(Uuid::new_v4());

    let launch = provider.dispatch(operation(&session, start()), session.clone());
    let cancelled = timeout(Duration::from_millis(100), launch).await;

    assert!(cancelled.is_err());
    assert_eq!(*calls.prepared.lock().unwrap(), 1);
    // What `launch` created is its own to remove.
    assert!(calls.finished.lock().unwrap().is_empty());
    let gone = provider.inspect_session(session.clone()).await.unwrap();
    assert_eq!(gone.status, TruthStatus::PermissionUnavailable);
    let launch = provider.dispatch(operation(&session, start()), session.clone());
    // The gate still counts the cancelled start, so this one passes.
    let launched = timeout(LONG, launch).await.unwrap();
    let running = ended(SessionState::Running, RunOutcome::None);
    assert_eq!(payloads(launched.unwrap()), [running]);
}

#[tokio::test]
async fn a_session_that_is_only_prepared_can_be_stopped_but_not_answered() {
    let folder = tempfile::tempdir().unwrap();
    let calls = Arc::new(Calls::default());
    let gate = halted();
    let adapter = TestAdapter::new(&calls, &folder, &gate);
    let (provider, _reports) = SupervisedProvider::with_adapter(adapter, limits());
    let session = session(Uuid::new_v4());
    let cancelled = [ended(SessionState::Interrupted, RunOutcome::Cancelled)];

    let launch = provider.dispatch(operation(&session, start()), session.clone());
    let act = async {
        let prepared = provider.inspect_session(session.clone()).await.unwrap();
        assert_eq!(prepared.status, TruthStatus::Applied);
        assert_eq!(provider.processes().unwrap(), 0);
        let reply = CommandKind::Reply {
            approval_id: Uuid::new_v4(),
            expected_revision: 1,
            decision: Decision::Once,
        };
        let answered = provider.dispatch(operation(&session, reply), session.clone());
        assert_eq!(answered.await.unwrap_err(), SessionError::Conflict);
        // A stop for an earlier run of the session leaves this one alone.
        let mut earlier = session.clone();
        earlier.run_id = Uuid::new_v4();
        let stop = provider.dispatch(operation(&earlier, CommandKind::Stop), earlier.clone());
        assert_eq!(payloads(stop.await.unwrap()), cancelled);
        let prepared = provider.inspect_session(session.clone()).await.unwrap();
        assert_eq!(prepared.status, TruthStatus::Applied);
        let stop = provider.dispatch(operation(&session, CommandKind::Stop), session.clone());
        assert_eq!(payloads(stop.await.unwrap()), cancelled);
    };
    let both = async { tokio::join!(biased; launch, act) };
    let (launched, ()) = timeout(LONG, both).await.unwrap();

    assert_eq!(payloads(launched.unwrap()), cancelled);
    assert_eq!(*calls.created.lock().unwrap(), 0);
    assert_eq!(provider.processes().unwrap(), 0);
}

#[tokio::test]
async fn a_run_that_was_not_launched_ends_as_its_provider_chooses() {
    let error = |message: &str| SessionEventPayload::ErrorReported {
        message: message.into(),
    };
    let failed = ended(SessionState::Failed, RunOutcome::Failed);
    let resumable = ended(SessionState::Idle, RunOutcome::Failed);
    let shown = Some("Too many runs.".to_string());
    for (refuses, can_resume, expected) in [
        (Some(None), false, vec![failed.clone()]),
        (
            Some(shown.clone()),
            false,
            vec![error("Too many runs."), failed.clone()],
        ),
        (
            Some(shown),
            true,
            vec![error("Too many runs."), resumable.clone()],
        ),
        // The process could not be created.
        (None, false, vec![failed]),
        (
            None,
            true,
            vec![error("It could not be started."), resumable],
        ),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let calls = Arc::new(Calls::default());
        let mut adapter = TestAdapter::new(&calls, &folder, &unhalted());
        let prepared = refuses.is_none();
        adapter.refuses = refuses;
        adapter.resumable = can_resume;
        adapter.program = Some(folder.path().join("missing.exe"));
        let (provider, _reports) = SupervisedProvider::with_adapter(adapter, limits());
        let session = session(Uuid::new_v4());
        // Twice, because the first must not keep the session.
        for attempt in 1..=2 {
            let launch = provider.dispatch(operation(&session, start()), session.clone());
            assert_eq!(payloads(launch.await.unwrap()), expected);
            // A refused start has removed its own work.
            let finished = if prepared { attempt } else { 0 };
            assert_eq!(calls.finished.lock().unwrap().len(), finished);
        }
    }
}

#[tokio::test]
async fn a_message_the_adapter_rejects_ends_the_run() {
    let folder = tempfile::tempdir().unwrap();
    let calls = Arc::new(Calls::default());
    let mut adapter = TestAdapter::new(&calls, &folder, &unhalted());
    adapter.message = Err("not supported".into());
    let (provider, mut reports) = SupervisedProvider::with_adapter(adapter, limits());
    let session = session(Uuid::new_v4());
    provider
        .dispatch(operation(&session, start()), session.clone())
        .await
        .unwrap();

    let report = timeout(LONG, reports.recv()).await.unwrap().unwrap();

    let payloads: Vec<_> = report.events.into_iter().map(|e| e.payload).collect();
    assert_eq!(
        payloads,
        [
            SessionEventPayload::ErrorReported {
                message: "not supported".into()
            },
            SessionEventPayload::StateChanged {
                state: SessionState::Interrupted,
                outcome: RunOutcome::Unknown
            },
        ]
    );
    assert_eq!(provider.processes().unwrap(), 0);
    assert_eq!(*calls.finished.lock().unwrap(), [session.run_id]);
}

// Approvals that are checked again

/// A run of the simulator whose request waits for a decision.
struct Asked {
    provider: SupervisedProvider<TestAdapter>,
    reports: Reports,
    session: CodingSession,
    approval_id: Uuid,
    calls: Arc<Calls>,
    rechecked: Arc<Notify>,
    folder: tempfile::TempDir,
}

const ORIGINAL: &str = "status: draft\n";

impl Asked {
    async fn new(
        config: SupervisorConfig,
        recheck: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        Self::with_consent(config, recheck, None).await
    }

    async fn with_consent(
        config: SupervisorConfig,
        recheck: impl Fn() -> bool + Send + Sync + 'static,
        consent: Option<Consent>,
    ) -> Self {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("example.txt"), ORIGINAL).unwrap();
        let calls = Arc::new(Calls::default());
        let mut adapter = TestAdapter::new(&calls, &folder, &unhalted());
        adapter.scenario = Scenario::Normal;
        adapter.recheck = Some(Box::new(recheck));
        adapter.consent = consent;
        let rechecked = adapter.rechecked.clone();
        let (provider, mut reports) = SupervisedProvider::with_adapter(adapter, config);
        let session = session(Uuid::new_v4());
        let launch = provider.dispatch(operation(&session, start()), session.clone());
        launch.await.unwrap();
        let report = timeout(LONG, reports.recv()).await.unwrap().unwrap();
        let SessionEventPayload::ApprovalAsked { approval } = &report.events[0].payload else {
            panic!("{:?}", report.events)
        };
        let approval_id = approval.id;
        report.recorded.send(Ok(())).unwrap();
        Self {
            provider,
            reports,
            session,
            approval_id,
            calls,
            rechecked,
            folder,
        }
    }

    async fn stop(&self) {
        let stop = operation(&self.session, CommandKind::Stop);
        let stopped = self.provider.dispatch(stop, self.session.clone()).await;
        let cancelled = ended(SessionState::Interrupted, RunOutcome::Cancelled);
        assert_eq!(payloads(stopped.unwrap()), [cancelled]);
    }

    async fn approve(&self) -> Result<Vec<SessionEventPayload>, SessionError> {
        let reply = CommandKind::Reply {
            approval_id: self.approval_id,
            expected_revision: 1,
            decision: Decision::Once,
        };
        let reply = operation(&self.session, reply);
        let answered = self.provider.dispatch(reply, self.session.clone()).await;
        answered.map(payloads)
    }

    fn withdrawn(&self, reason: WithdrawnReason) -> Vec<SessionEventPayload> {
        let approval_id = self.approval_id;
        vec![
            SessionEventPayload::ApprovalWithdrawn {
                approval_id,
                reason,
            },
            ended(SessionState::Running, RunOutcome::None),
        ]
    }

    /// Waits for the end, after which nothing can change the file any more.
    async fn assert_unchanged(mut self) {
        let end = async {
            while let Some(report) = self.reports.recv().await {
                let settled = |event: &ProviderEvent| matches!(&event.payload, SessionEventPayload::StateChanged { state, .. } if state.is_settled());
                let over = report.events.iter().any(settled);
                let _ = report.recorded.send(Ok(()));
                if over {
                    return;
                }
            }
        };
        timeout(LONG, end).await.unwrap();
        assert_eq!(self.provider.processes().unwrap(), 0);
        let file = std::fs::read_to_string(self.folder.path().join("example.txt"));
        assert_eq!(file.unwrap(), ORIGINAL);
    }
}

#[tokio::test]
async fn an_approval_is_checked_again_without_blocking_the_runtime() {
    let asked = Asked::new(limits(), || true).await;
    let resolved = SessionEventPayload::ApprovalResolved {
        approval_id: asked.approval_id,
        decision: Decision::Once,
    };
    let running = ended(SessionState::Running, RunOutcome::None);
    assert_eq!(asked.approve().await.unwrap(), [resolved, running]);
    let threads = asked.calls.blocking.lock().unwrap().clone();
    assert_eq!(threads.len(), 2);
    assert!(!threads.contains(&thread::current().id()));
}

#[tokio::test]
async fn an_approval_that_expires_while_it_is_checked_is_not_passed_on() {
    let config = SupervisorConfig {
        approval_deadline: Duration::from_millis(500),
        ..limits()
    };
    // Ends after the deadline, but before a check of the file is given up, and approves.
    let slow = || {
        thread::sleep(Duration::from_millis(700));
        true
    };
    let asked = Asked::new(config, slow).await;
    let expired = asked.withdrawn(WithdrawnReason::Expired);
    let answered = asked.approve().await;
    asked.assert_unchanged().await;
    assert_eq!(answered.unwrap(), expired);
}

#[tokio::test]
async fn an_approval_that_cannot_be_checked_is_not_passed_on() {
    let never: fn() -> bool = || {
        thread::sleep(PROVIDER_TIMEOUT);
        true
    };
    for recheck in [|| false, || panic!("the check failed"), never] {
        let asked = Asked::new(limits(), recheck).await;
        let changed = asked.withdrawn(WithdrawnReason::TargetChanged);
        let answered = timeout(PROVIDER_TIMEOUT, asked.approve()).await;
        assert_eq!(answered.unwrap().unwrap(), changed);
        asked.assert_unchanged().await;
    }
}

#[tokio::test]
async fn consent_that_is_withdrawn_is_told_from_consent_that_cannot_be_checked() {
    for (consent, reason) in [
        (Consent::Withdrawn, WithdrawnReason::ConnectionLost),
        (Consent::Unreadable, WithdrawnReason::CheckFailed),
        (Consent::Stalled, WithdrawnReason::CheckFailed),
    ] {
        let asked = Asked::with_consent(limits(), || true, Some(consent)).await;
        let withdrawn = asked.withdrawn(reason);
        let answered = timeout(PROVIDER_TIMEOUT, asked.approve()).await;
        assert_eq!(answered.unwrap().unwrap(), withdrawn);
        // The file is not even looked at.
        assert_eq!(asked.calls.blocking.lock().unwrap().len(), 1);
        asked.assert_unchanged().await;
    }
}

#[tokio::test]
async fn a_stop_while_an_approval_is_checked_prevents_the_change() {
    let checking = Arc::new(Notify::new());
    let (resume, resumed) = std::sync::mpsc::channel();
    let (started, resumed) = (checking.clone(), Mutex::new(resumed));
    let check = move || {
        started.notify_one();
        resumed.lock().unwrap().recv().unwrap();
        true
    };
    let asked = Asked::new(limits(), check).await;
    let stop = async {
        checking.notified().await;
        asked.stop().await;
        resume.send(()).unwrap();
    };
    let (answered, ()) = tokio::join!(asked.approve(), stop);
    let lost = asked.withdrawn(WithdrawnReason::ConnectionLost);
    assert_eq!(answered.unwrap(), lost);
    asked.assert_unchanged().await;
}

#[tokio::test]
async fn a_stop_after_the_last_check_still_prevents_the_change() {
    let asked = Asked::new(limits(), || true).await;
    let mut approve = Box::pin(asked.approve());
    tokio::select! {
        biased;
        answered = &mut approve => panic!("{answered:?}"),
        () = asked.rechecked.notified() => {}
    }
    // The approval is sent in the poll that gets the result of the check. This runs on one
    // thread, so nothing has written it to the helper when the stop begins.
    thread::sleep(Duration::from_millis(200));
    let sent = std::future::poll_fn(|context| Poll::Ready(approve.as_mut().poll(context)));
    assert!(sent.await.is_pending());
    asked.stop().await;
    let lost = asked.withdrawn(WithdrawnReason::ConnectionLost);
    assert_eq!(approve.await.unwrap(), lost);
    asked.assert_unchanged().await;
}
