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
    run_stream::activity,
    run_supervisor::{
        LaunchSpec, Refusal, Reports, RunAdapter, RunFacts, SupervisedProvider, SupervisorConfig,
    },
};

pub const SIMULATED_FILE: &str = "example.txt";
pub const SIMULATED_CONTENT: &str = "status: draft\n";
pub const TALKATIVE_LINES: usize = 200;
/// Below the 30 minutes after which Claude's documentation says an idle tool call ends.
const APPROVAL_DEADLINE: Duration = Duration::from_secs(25 * 60);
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
        let limits = SupervisorConfig {
            approval_deadline: config.approval_deadline,
            exit_limit: EXIT_LIMIT,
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
                return Err(Refusal::Failed(format!("{name} is missing")));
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
        .map_err(|_| Refusal::Failed("the launch line could not be written".into()))?;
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
        _: &mut RunFacts,
        message: &Value,
    ) -> Result<Vec<SessionEventPayload>, String> {
        Ok(activity(message))
    }

    fn present(&self, _: &CodingSession, request: &ApprovalRequest) -> Result<Shown, &'static str> {
        present(request)
    }

    fn ended(
        &self,
        facts: &RunFacts,
        code: Option<i32>,
        _: &str,
    ) -> (SessionState, RunOutcome, Option<String>) {
        let (state, outcome) = ended_as(code, facts.output.as_deref(), facts.denied);
        (state, outcome, None)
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
