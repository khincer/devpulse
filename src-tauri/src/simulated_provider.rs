//! Runs the local simulator the way a real command-line provider would run: one supervised
//! process per run, which must ask Devpulse before it changes anything. The simulator works
//! in a private folder, never in the project, and contacts no service.
use std::{io, path::PathBuf, time::Duration};

use async_trait::async_trait;
use devpulse_core::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    approval_ipc::ApprovalRequest,
    approval_request::{Shown, present},
    run_slots::RunSlots,
    run_stream::{activity, failure_text, outcome},
    run_supervisor::{
        APPROVAL_DEADLINE, LaunchSpec, Refusal, Reports, RunAdapter, RunFacts, STALL_LIMIT,
        START_LIMIT, SupervisedProvider, SupervisorConfig,
    },
};

pub const SIMULATED_FILE: &str = "example.txt";
pub const SIMULATED_CONTENT: &str = "status: draft\n";
pub const TALKATIVE_LINES: usize = 200;
const EXIT_LIMIT: Duration = Duration::from_secs(2);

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

pub type SimulatedProvider = SupervisedProvider<SimulatedAdapter>;

impl SimulatedProvider {
    pub fn new(config: SimulationConfig) -> (Self, Reports) {
        Self::counting(config, RunSlots::unlimited())
    }

    /// Counts its live runs in `slots`.
    pub fn counting(config: SimulationConfig, slots: RunSlots) -> (Self, Reports) {
        let limits = SupervisorConfig {
            approval_deadline: config.approval_deadline,
            exit_limit: EXIT_LIMIT,
            start_limit: START_LIMIT,
            stall_limit: STALL_LIMIT,
            drafts: None,
            slots,
        };
        Self::with_adapter(SimulatedAdapter(config), limits)
    }
}

pub struct SimulatedAdapter(SimulationConfig);

#[async_trait]
impl RunAdapter for SimulatedAdapter {
    fn kind(&self) -> SessionProviderKind {
        SessionProviderKind::Simulation
    }

    async fn launch(
        &self,
        session: &CodingSession,
        prompt: &str,
        pipe: &str,
    ) -> Result<LaunchSpec, Refusal> {
        if self.0.scenario == Scenario::HangStart {
            return std::future::pending().await;
        }
        for program in [&self.0.simulator, &self.0.helper] {
            if !program.is_file() {
                let name = program.file_name().unwrap_or_default().to_string_lossy();
                return Err(Refusal::new(format!("{name} is missing")));
            }
        }
        let folder = self.0.work.join(session.run_id.to_string());
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join(SIMULATED_FILE), SIMULATED_CONTENT)?;
        let mut launch = serde_json::to_vec(&Launch {
            helper: self.0.helper.clone(),
            pipe: pipe.into(),
            run_id: session.run_id,
            scenario: self.0.scenario,
            prompt: prompt.into(),
        })
        .map_err(|_| Refusal::new("the launch line could not be written"))?;
        launch.push(b'\n');
        let root = std::env::var_os("SystemRoot");
        Ok(LaunchSpec {
            program: self.0.simulator.clone(),
            args: vec![],
            env: root
                .map(|root| ("SystemRoot".into(), root))
                .into_iter()
                .collect(),
            cwd: folder,
            stdin: launch,
            held: vec![],
        })
    }

    fn message(
        &self,
        _: &CodingSession,
        _: &mut RunFacts,
        message: &Value,
    ) -> Result<Vec<SessionEventPayload>, String> {
        Ok(activity(message))
    }

    fn present(
        &self,
        _: &CodingSession,
        request: &ApprovalRequest,
        _: Duration,
    ) -> Result<Shown, &'static str> {
        present(request)
    }

    /// Its file is in a folder that only the run uses.
    fn still_valid(&self, _: &CodingSession, _: &Shown) -> bool {
        true
    }

    /// It never touches the project. Consent is checked when a decision is recorded.
    async fn still_allowed(&self, _: &CodingSession) -> Result<bool, Refusal> {
        Ok(true)
    }

    fn ended(
        &self,
        _: &CodingSession,
        facts: &RunFacts,
        code: Option<i32>,
        stderr: &str,
    ) -> (SessionState, RunOutcome, Option<String>) {
        let (state, outcome) = with_state(outcome(code, facts));
        (state, outcome, failure_text(facts, code, stderr))
    }

    async fn before_input(&self) {
        if self.0.scenario == Scenario::HangLaunch {
            std::future::pending::<()>().await;
        }
    }

    fn keep_serving(&self) -> bool {
        self.0.scenario != Scenario::ServingLost
    }
}

fn with_state(outcome: RunOutcome) -> (SessionState, RunOutcome) {
    let state = match outcome {
        RunOutcome::Succeeded | RunOutcome::Denied | RunOutcome::Refused => SessionState::Idle,
        RunOutcome::Failed => SessionState::Failed,
        _ => SessionState::Interrupted,
    };
    (state, outcome)
}

/// How a run ended, from its exit code and its whole stream, which is absent if it could not
/// be read. The supervisor reads the stream by itself; this applies the same rules to a
/// stream that is already complete.
pub fn ended_as(
    code: Option<i32>,
    output: Option<&[u8]>,
    denied: bool,
) -> (SessionState, RunOutcome) {
    let mut facts = RunFacts {
        unreadable: output.is_none(),
        denied,
        ..Default::default()
    };
    let lines = output.unwrap_or_default().split(|byte| *byte == b'\n');
    for line in lines.filter(|line| !line.trim_ascii().is_empty()) {
        match serde_json::from_slice::<Value>(line) {
            Ok(message) if message["type"] == "result" => facts.result = Some(message),
            Ok(_) => {}
            Err(_) => facts.unreadable = true,
        }
    }
    with_state(outcome(code, &facts))
}
