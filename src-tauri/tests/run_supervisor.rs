//! What run supervision promises to any provider. A test adapter starts the real simulator.
#![cfg(windows)]
use async_trait::async_trait;
use devpulse_core::*;
use devpulse_desktop::{
    approval_ipc::ApprovalRequest,
    approval_request::Shown,
    run_supervisor::{
        LaunchSpec, Refusal, RunAdapter, RunFacts, SupervisedProvider, SupervisorConfig,
    },
    simulated_provider::{Launch, Scenario},
};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::Barrier, time::timeout};
use uuid::Uuid;

const LONG: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Calls {
    /// How many processes were created.
    created: Mutex<usize>,
    finished: Mutex<Vec<Uuid>>,
}

struct TestAdapter {
    calls: Arc<Calls>,
    folder: PathBuf,
    scenario: Scenario,
    /// Every start waits here while it is prepared.
    prepared: Barrier,
    /// What reading any message returns.
    message: Result<(), String>,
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
        self.prepared.wait().await;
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
            program: env!("CARGO_BIN_EXE_devpulse-simulated-provider").into(),
            args: vec![],
            env: vec![("SystemRoot".into(), root)],
            cwd: self.folder.clone(),
            stdin,
            held: vec![],
        })
    }

    fn message(&self, _: &mut RunFacts, _: &Value) -> Result<Vec<SessionEventPayload>, String> {
        self.message.clone().map(|()| vec![])
    }

    fn present(&self, _: &CodingSession, _: &ApprovalRequest) -> Result<Shown, &'static str> {
        Err("Never allowed.")
    }

    fn ended(
        &self,
        facts: &RunFacts,
        _: Option<i32>,
        _: &str,
    ) -> (SessionState, RunOutcome, Option<String>) {
        let error = facts.unreadable.then(|| "unreadable".into());
        (SessionState::Interrupted, RunOutcome::Unknown, error)
    }

    fn finished(&self, session: &CodingSession) {
        self.calls.finished.lock().unwrap().push(session.run_id);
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
    }
}

#[tokio::test]
async fn two_starts_prepared_at_once_launch_one_run() {
    let folder = tempfile::tempdir().unwrap();
    let calls = Arc::new(Calls::default());
    let adapter = TestAdapter {
        calls: calls.clone(),
        folder: folder.path().into(),
        scenario: Scenario::Stall,
        // Neither start goes on until both have found the session free.
        prepared: Barrier::new(2),
        message: Ok(()),
    };
    let (provider, mut reports) = SupervisedProvider::with_adapter(adapter, limits());
    let first = session(Uuid::new_v4());
    let second = session(first.id);

    let both = async {
        tokio::join!(
            provider.dispatch(operation(&first, start()), first.clone()),
            provider.dispatch(operation(&second, start()), second.clone()),
        )
    };
    let (a, b) = timeout(LONG, both).await.unwrap();

    let (winner, loser, refused) = match (a, b) {
        (Ok(_), refused) => (first, second, refused),
        (refused, Ok(_)) => (second, first, refused),
        (a, b) => panic!("neither start won: {a:?} {b:?}"),
    };
    assert_eq!(refused.unwrap_err(), SessionError::Conflict);
    assert_eq!(*calls.created.lock().unwrap(), 1);
    assert_eq!(*calls.finished.lock().unwrap(), [loser.run_id]);
    let live = provider.inspect_session(winner.clone()).await.unwrap();
    assert_eq!(live.status, TruthStatus::Applied);

    let stop = operation(&winner, CommandKind::Stop);
    provider.dispatch(stop, winner.clone()).await.unwrap();
    assert_eq!(provider.processes().unwrap(), 0);
    // The end is reported once the run is finished.
    let report = timeout(LONG, reports.recv()).await.unwrap().unwrap();
    assert_eq!(report.run_id, winner.run_id);
    assert_eq!(
        *calls.finished.lock().unwrap(),
        [loser.run_id, winner.run_id]
    );
}

#[tokio::test]
async fn a_message_the_adapter_rejects_ends_the_run() {
    let folder = tempfile::tempdir().unwrap();
    let calls = Arc::new(Calls::default());
    let adapter = TestAdapter {
        calls: calls.clone(),
        folder: folder.path().into(),
        // It never ends by itself.
        scenario: Scenario::Stall,
        prepared: Barrier::new(1),
        message: Err("not supported".into()),
    };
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
