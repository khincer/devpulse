//! The approval path end to end: real processes, a real pipe and a real database, with every
//! file in a temporary folder and no provider contacted.
#![cfg(windows)]
#[path = "../src/session_runtime.rs"]
#[allow(dead_code)]
mod session_runtime;
#[path = "../../crates/devpulse-adapters/tests/support/mod.rs"]
mod support;

use devpulse_adapters::SqliteProjectRepository;
use devpulse_core::*;
use devpulse_desktop::simulated_provider::{
    Scenario, SimulatedProvider, SimulationConfig, TALKATIVE_LINES,
};
use std::{
    future::Future,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use support::*;
use tokio::io::{AsyncBufReadExt, BufReader};
use uuid::Uuid;

const ORIGINAL: &str = "status: draft\n";
const EDITED: &str = "status: reviewed\n";
const LONG: Duration = Duration::from_secs(60);

struct Sim {
    f: Fixture,
    work: PathBuf,
    service: Arc<SessionService<SqliteProjectRepository, SimulatedProvider>>,
}

fn config(work: &Path, scenario: Scenario, approval_deadline: Duration) -> SimulationConfig {
    SimulationConfig {
        simulator: env!("CARGO_BIN_EXE_devpulse-simulated-provider").into(),
        helper: env!("CARGO_BIN_EXE_devpulse-approvals").into(),
        work: work.into(),
        scenario,
        approval_deadline,
    }
}

impl Sim {
    async fn new(scenario: Scenario) -> Self {
        Self::with(scenario, LONG, |_| {}).await
    }

    async fn with(
        scenario: Scenario,
        deadline: Duration,
        change: impl FnOnce(&mut SimulationConfig),
    ) -> Self {
        let f = Fixture::new().await;
        std::fs::write(f.dir.path().join("example.txt"), ORIGINAL).unwrap();
        let work = f.dir.path().join("simulation");
        let mut config = config(&work, scenario, deadline);
        change(&mut config);
        let service = connect(&f.repo, config);
        Self { f, work, service }
    }

    async fn start(&self) -> CodingSession {
        self.f.start(&self.service).await
    }

    async fn send(&self, session: Uuid, kind: CommandKind) -> Result<CodingSession, SessionError> {
        self.f.run(&self.service, session, kind).await
    }

    async fn pending(&self) -> SessionApproval {
        eventually("an approval request", || async {
            self.f.repo.list_approvals().await.unwrap().pop()
        })
        .await
    }

    async fn settled(&self, session: Uuid) -> CodingSession {
        eventually("the run to end", || async {
            let session = self.f.snapshot(session).await.session;
            session.state.is_settled().then_some(session)
        })
        .await
    }

    fn folder(&self, run: Uuid) -> PathBuf {
        self.work.join(run.to_string())
    }

    fn file(&self, run: Uuid) -> String {
        std::fs::read_to_string(self.folder(run).join("example.txt")).unwrap()
    }

    /// The run changed nothing it was not allowed to, in its own folder or the project.
    fn assert_untouched(&self, run: Uuid) {
        assert_eq!(self.file(run), ORIGINAL);
        self.assert_project_untouched();
    }

    fn assert_project_untouched(&self) {
        let project = self.f.dir.path().join("example.txt");
        assert_eq!(std::fs::read_to_string(project).unwrap(), ORIGINAL);
    }

    async fn asked(&self, session: Uuid) -> usize {
        let history = self.f.history(session).await;
        history
            .iter()
            .filter(|e| matches!(e.payload, SessionEventPayload::ApprovalAsked { .. }))
            .count()
    }

    async fn activity(&self, session: Uuid) -> Vec<SessionEventPayload> {
        use SessionEventPayload::*;
        let history = self.f.history(session).await.into_iter();
        history
            .map(|e| e.payload)
            .filter(|p| {
                matches!(
                    p,
                    OutputAdded { .. }
                        | ToolStarted { .. }
                        | ToolFinished { .. }
                        | UsageReported { .. }
                        | ErrorReported { .. }
                )
            })
            .collect()
    }

    async fn withdrawn(&self, session: Uuid) -> Option<WithdrawnReason> {
        let history = self.f.history(session).await;
        history.into_iter().find_map(|e| match e.payload {
            SessionEventPayload::ApprovalWithdrawn { reason, .. } => Some(reason),
            _ => None,
        })
    }
}

fn connect(
    repo: &SqliteProjectRepository,
    config: SimulationConfig,
) -> Arc<SessionService<SqliteProjectRepository, SimulatedProvider>> {
    let (provider, reports) = SimulatedProvider::new(config);
    let service = Arc::new(SessionService::new(repo.clone(), provider));
    tokio::spawn(session_runtime::record_reports(
        Arc::downgrade(&service),
        reports,
        |_| {},
    ));
    service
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
    tokio::time::timeout(Duration::from_secs(20), waiting)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

/// Windows refuses to rename a folder while any process uses it as its working directory.
/// The simulator and the helper it starts both do.
fn in_use(folder: &Path) -> bool {
    let probe = folder.with_extension("probe");
    if std::fs::rename(folder, &probe).is_err() {
        return true;
    }
    std::fs::rename(probe, folder).unwrap();
    false
}

/// Windows can take some milliseconds to release the folder of a process that has ended. A
/// process that is still alive never releases it.
async fn assert_no_process_left(folder: &Path) {
    eventually("every process to end", || async {
        (!in_use(folder)).then_some(())
    })
    .await
}

#[tokio::test]
async fn approving_once_makes_exactly_the_change_that_was_shown() {
    let sim = Sim::new(Scenario::Normal).await;
    let started = sim.start().await;
    assert_eq!(started.state, SessionState::Running);
    let pending = sim.pending().await;
    assert_eq!(
        pending.resources,
        [
            r#"file_path: "example.txt""#,
            r#"old_string: "status: draft\n""#,
            r#"new_string: "status: reviewed\n""#,
        ]
    );
    sim.assert_untouched(started.run_id);

    let answered = sim
        .send(started.id, reply(&pending, Decision::Once))
        .await
        .unwrap();
    assert_eq!(answered.state, SessionState::Running);
    let done = sim.settled(started.id).await;
    assert_eq!(
        (done.state, done.outcome),
        (SessionState::Idle, RunOutcome::Succeeded)
    );
    assert_eq!(sim.file(started.run_id), EDITED);
    sim.assert_project_untouched();
    assert_no_process_left(&sim.folder(started.run_id)).await;
}

#[tokio::test]
async fn activity_is_shown_while_the_run_is_still_going() {
    let sim = Sim::new(Scenario::Normal).await;
    let started = sim.start().await;
    let pending = sim.pending().await;
    let shown = eventually("the tool call", || async {
        let activity = sim.activity(started.id).await;
        (activity.len() == 2).then_some(activity)
    })
    .await;
    assert!(matches!(&shown[0], SessionEventPayload::OutputAdded { text } if !text.is_empty()));
    let call_id = pending.provider_request_id.clone();
    assert_eq!(
        shown[1],
        SessionEventPayload::ToolStarted {
            call_id: call_id.clone(),
            tool: "Edit".into(),
            target: "example.txt".into(),
        }
    );
    assert!(!sim.f.snapshot(started.id).await.session.state.is_settled());

    sim.send(started.id, reply(&pending, Decision::Once))
        .await
        .unwrap();
    sim.settled(started.id).await;
    assert_eq!(
        sim.activity(started.id).await[2..],
        [
            SessionEventPayload::ToolFinished {
                call_id,
                outcome: ToolOutcome::Succeeded,
            },
            SessionEventPayload::UsageReported {
                input_tokens: 0,
                output_tokens: 0,
                cost_microusd: Some(0),
            },
        ]
    );
}

#[tokio::test]
async fn denying_changes_nothing() {
    let sim = Sim::new(Scenario::Normal).await;
    let started = sim.start().await;
    let pending = sim.pending().await;
    sim.send(started.id, reply(&pending, Decision::Reject))
        .await
        .unwrap();
    let done = sim.settled(started.id).await;
    assert_eq!(
        (done.state, done.outcome),
        (SessionState::Idle, RunOutcome::Denied)
    );
    sim.assert_untouched(started.run_id);
}

#[tokio::test]
async fn an_unanswered_request_expires_without_a_change() {
    let sim = Sim::with(Scenario::Normal, Duration::from_millis(300), |_| {}).await;
    let started = sim.start().await;
    let done = sim.settled(started.id).await;
    assert_eq!(done.outcome, RunOutcome::Refused);
    assert_eq!(
        sim.withdrawn(started.id).await,
        Some(WithdrawnReason::Expired)
    );
    sim.assert_untouched(started.run_id);

    let approval = sim.f.snapshot(started.id).await.approvals.remove(0);
    assert_eq!(approval.state, ApprovalState::Unavailable);
    for revision in [1, approval.revision] {
        let late = CommandKind::Reply {
            approval_id: approval.id,
            expected_revision: revision,
            decision: Decision::Once,
        };
        assert_eq!(
            sim.send(started.id, late).await,
            Err(SessionError::Conflict)
        );
    }
    sim.assert_untouched(started.run_id);
}

#[tokio::test]
async fn a_stale_answer_is_refused_and_the_request_stays_open() {
    let sim = Sim::new(Scenario::Normal).await;
    let started = sim.start().await;
    let pending = sim.pending().await;
    let stale = CommandKind::Reply {
        approval_id: pending.id,
        expected_revision: pending.revision + 1,
        decision: Decision::Once,
    };
    assert_eq!(
        sim.send(started.id, stale).await,
        Err(SessionError::Conflict)
    );
    assert_eq!(sim.pending().await, pending);
    sim.assert_untouched(started.run_id);
}

#[tokio::test]
async fn an_answer_to_an_earlier_run_does_not_reach_the_next_one() {
    let sim = Sim::new(Scenario::Normal).await;
    let first = sim.start().await;
    let old = sim.pending().await;
    sim.send(first.id, CommandKind::Stop).await.unwrap();
    let second = sim.send(first.id, resume("Again")).await.unwrap();
    assert_ne!(second.run_id, first.run_id);
    let current = sim.pending().await;
    // The simulator reuses its request IDs, so only DevPulse's own identity tells them apart.
    assert_eq!(current.provider_request_id, old.provider_request_id);
    assert_eq!(
        sim.send(first.id, reply(&old, Decision::Once)).await,
        Err(SessionError::Conflict)
    );
    assert_eq!(sim.pending().await, current);
    sim.assert_untouched(first.run_id);
    sim.assert_untouched(second.run_id);
}

#[tokio::test]
async fn a_repeated_request_id_is_denied_without_asking_again() {
    let sim = Sim::new(Scenario::DuplicateRequest).await;
    let started = sim.start().await;
    let pending = sim.pending().await;
    sim.send(started.id, reply(&pending, Decision::Once))
        .await
        .unwrap();
    let done = sim.settled(started.id).await;
    assert_eq!(done.outcome, RunOutcome::Refused);
    assert_eq!(sim.asked(started.id).await, 1);
    // The repeat asked for a different change.
    assert_eq!(sim.file(started.run_id), EDITED);
}

#[tokio::test]
async fn repeating_an_answer_delivers_it_once() {
    let sim = Sim::new(Scenario::Normal).await;
    let started = sim.start().await;
    let pending = sim.pending().await;
    let key = Uuid::new_v4();
    let answer = || {
        sim.service.execute(
            sim.f.project,
            None,
            Some(started.id),
            key,
            reply(&pending, Decision::Once),
            now(),
        )
    };
    let (a, b) = tokio::join!(answer(), answer());
    a.unwrap();
    b.unwrap();
    sim.settled(started.id).await;
    answer().await.unwrap();
    let resolved = sim
        .f
        .history(started.id)
        .await
        .into_iter()
        .filter(|e| matches!(e.payload, SessionEventPayload::ApprovalResolved { .. }))
        .count();
    assert_eq!(resolved, 1);
    assert_eq!(sim.file(started.run_id), EDITED);
}

#[tokio::test]
async fn requests_that_cannot_be_shown_are_denied_and_never_offered() {
    for scenario in [
        Scenario::MalformedRequest,
        Scenario::OversizedRequest,
        Scenario::ShellTool,
    ] {
        let sim = Sim::new(scenario).await;
        let started = sim.start().await;
        let done = sim.settled(started.id).await;
        assert_eq!(done.outcome, RunOutcome::Refused, "{scenario:?}");
        assert_eq!(sim.asked(started.id).await, 0, "{scenario:?}");
        sim.assert_untouched(started.run_id);
    }
}

#[tokio::test]
async fn a_provider_that_crashes_while_waiting_leaves_an_unknown_outcome() {
    let sim = Sim::new(Scenario::CrashWhileWaiting).await;
    let started = sim.start().await;
    let done = sim.settled(started.id).await;
    assert_eq!(
        (done.state, done.outcome),
        (SessionState::Interrupted, RunOutcome::Unknown)
    );
    assert!(sim.f.repo.list_approvals().await.unwrap().is_empty());
    sim.assert_untouched(started.run_id);
    assert_no_process_left(&sim.folder(started.run_id)).await;
}

#[tokio::test]
async fn losing_the_helper_withdraws_the_request_and_changes_nothing() {
    let sim = Sim::new(Scenario::HelperLost).await;
    let started = sim.start().await;
    let done = sim.settled(started.id).await;
    assert_eq!(done.state, SessionState::Failed);
    let reported = SessionEventPayload::ErrorReported {
        message: "error_during_execution".into(),
    };
    assert!(sim.activity(started.id).await.contains(&reported));
    assert_eq!(sim.asked(started.id).await, 1);
    assert_eq!(
        sim.withdrawn(started.id).await,
        Some(WithdrawnReason::ConnectionLost)
    );
    assert!(sim.f.repo.list_approvals().await.unwrap().is_empty());
    sim.assert_untouched(started.run_id);
}

#[tokio::test]
async fn stop_ends_a_stalled_run_and_a_waiting_approval() {
    for scenario in [Scenario::Stall, Scenario::Normal] {
        let sim = Sim::new(scenario).await;
        let started = sim.start().await;
        let folder = sim.folder(started.run_id);
        if scenario == Scenario::Normal {
            sim.pending().await;
            assert!(in_use(&folder), "the run should be using its folder");
        }
        let stopped = sim.send(started.id, CommandKind::Stop).await.unwrap();
        assert_eq!(stopped.outcome, RunOutcome::Cancelled);
        assert_no_process_left(&folder).await;
        assert!(sim.f.repo.list_approvals().await.unwrap().is_empty());
        sim.assert_untouched(started.run_id);
        // The ended process must not change the recorded outcome afterwards.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(sim.f.snapshot(started.id).await.session, stopped);
    }
}

#[tokio::test]
async fn stop_during_a_pending_start_prevents_the_launch() {
    let sim = Sim::new(Scenario::HangStart).await;
    let stop = async {
        let session = eventually("the start to be recorded", || async {
            let sessions = sim.f.repo.list_sessions(sim.f.project, None).await.unwrap();
            sessions.into_iter().next()
        })
        .await;
        sim.send(session.id, CommandKind::Stop).await.unwrap()
    };
    let launch = sim.service.execute(
        sim.f.project,
        Some(sim.f.task),
        None,
        Uuid::new_v4(),
        start("Explain"),
        now(),
    );
    let began = std::time::Instant::now();
    let (launched, stopped) = tokio::join!(launch, stop);
    assert!(began.elapsed() < Duration::from_secs(4), "stop waited");
    assert!(launched.is_err());
    assert_eq!(stopped.outcome, RunOutcome::Cancelled);
    assert!(!sim.folder(stopped.run_id).exists(), "the run was launched");
}

#[tokio::test]
async fn revoking_consent_withdraws_the_request_and_ends_the_run() {
    let sim = Sim::new(Scenario::Normal).await;
    let started = sim.start().await;
    let pending = sim.pending().await;
    sim.f.repo.set_trust(sim.f.project, false).await.unwrap();
    assert!(sim.f.repo.list_approvals().await.unwrap().is_empty());
    assert!(
        sim.send(started.id, reply(&pending, Decision::Once))
            .await
            .is_err()
    );
    session_runtime::stop_active(&sim.service, sim.f.project)
        .await
        .unwrap();
    assert_no_process_left(&sim.folder(started.run_id)).await;
    sim.assert_untouched(started.run_id);
}

#[tokio::test]
async fn a_restart_never_replays_an_approval() {
    let sim = Sim::new(Scenario::Normal).await;
    let started = sim.start().await;
    let pending = sim.pending().await;
    let folder = sim.folder(started.run_id);
    let Sim { f, work, service } = sim;
    // Dropping the provider ends its processes, as closing the app does.
    drop(service);
    let restarted = connect(&f.repo, config(&work, Scenario::Normal, LONG));
    restarted.recover(now()).await.unwrap();
    let after = f.snapshot(started.id).await;
    assert_eq!(
        (after.session.state, after.session.outcome),
        (SessionState::Interrupted, RunOutcome::Unknown)
    );
    assert_eq!(after.approvals[0].state, ApprovalState::Unavailable);
    assert_eq!(
        f.run(&restarted, started.id, reply(&pending, Decision::Once))
            .await,
        Err(SessionError::Conflict)
    );
    assert_no_process_left(&folder).await;
    let left = std::fs::read_to_string(folder.join("example.txt")).unwrap();
    assert_eq!(left, ORIGINAL);
    assert_eq!(std::fs::read_dir(&work).unwrap().count(), 1, "relaunched");
}

#[tokio::test]
async fn recovery_leaves_a_live_run_alone() {
    let sim = Sim::new(Scenario::Normal).await;
    let started = sim.start().await;
    let pending = sim.pending().await;
    sim.service.recover(now()).await.unwrap();
    assert_eq!(sim.pending().await, pending);
    sim.send(started.id, reply(&pending, Decision::Once))
        .await
        .unwrap();
    assert_eq!(sim.settled(started.id).await.outcome, RunOutcome::Succeeded);
}

#[tokio::test]
async fn dropping_the_provider_ends_its_processes() {
    let sim = Sim::new(Scenario::Normal).await;
    let started = sim.start().await;
    // A visible request proves that the simulator and its helper are both running.
    sim.pending().await;
    let folder = sim.folder(started.run_id);
    assert!(in_use(&folder));
    drop(sim.service);
    assert_no_process_left(&folder).await;
}

#[tokio::test]
async fn a_missing_program_fails_the_start_without_leaving_it_uncertain() {
    let sim = Sim::with(Scenario::Normal, LONG, |c| {
        c.simulator = c.work.join("missing.exe");
    })
    .await;
    let started = sim.start().await;
    assert_eq!(
        (started.state, started.outcome),
        (SessionState::Failed, RunOutcome::Failed)
    );

    let sim = Sim::with(Scenario::Normal, LONG, |c| {
        c.helper = c.work.join("missing.exe");
    })
    .await;
    let started = sim.start().await;
    assert_eq!(started.state, SessionState::Failed);
}

/// Runs `action` and returns what it logged. Tests run on one thread, so nothing else is
/// captured.
async fn logged(action: impl Future<Output = ()>) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.txt");
    let log = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Arc::new(std::fs::File::create(&path).unwrap()))
        .finish();
    let capture = tracing::subscriber::set_default(log);
    action.await;
    drop(capture);
    std::fs::read_to_string(path).unwrap()
}

#[tokio::test]
async fn every_failed_start_logs_its_reason_without_session_content() {
    type Break = fn(&mut SimulationConfig);
    let cases: [(&str, Break); 3] = [
        ("devpulse-missing.exe", |c| {
            c.helper = c.work.with_file_name("devpulse-missing.exe");
        }),
        // The run folder cannot be created below a file.
        ("os error", |c| {
            c.work = c.work.with_file_name("example.txt");
        }),
        // The file exists, but Windows cannot run it.
        ("os error", |c| {
            c.simulator = c.work.with_file_name("example.txt");
        }),
    ];
    for (reason, break_it) in cases {
        let sim = Sim::with(Scenario::Normal, LONG, break_it).await;
        let log = logged(async {
            assert_eq!(sim.start().await.state, SessionState::Failed);
        })
        .await;
        assert_eq!(log.matches("Simulated session not started").count(), 1);
        assert!(log.contains(reason), "{log}");
        let folder = sim.f.dir.path().file_name().unwrap().to_string_lossy();
        assert!(!log.contains("Explain") && !log.contains(&*folder), "{log}");
    }
}

#[tokio::test]
async fn the_end_of_a_run_is_reported_until_it_is_saved() {
    let f = Fixture::new().await;
    let work = f.dir.path().join("simulation");
    let (provider, mut reports) = SimulatedProvider::new(config(&work, Scenario::Normal, LONG));
    let service = Arc::new(SessionService::new(f.repo.clone(), provider));
    let (sender, mut endings) = tokio::sync::mpsc::unbounded_channel();
    let saving = service.clone();
    tokio::spawn(async move {
        let mut refused = 0;
        while let Some(report) = reports.recv().await {
            let ending = matches!(
                &report.events[0].payload,
                SessionEventPayload::StateChanged { state, .. } if state.is_settled()
            );
            if ending {
                sender.send(report.events[0].id).unwrap();
            }
            let result = if ending && refused < 2 {
                refused += 1;
                Err(SessionError::Storage)
            } else {
                saving
                    .ingest(report.session_id, report.run_id, report.events, now())
                    .await
            };
            let _ = report.recorded.send(result);
        }
    });
    let sim = Sim { f, work, service };
    let started = sim.start().await;
    let pending = sim.pending().await;
    sim.send(started.id, reply(&pending, Decision::Once))
        .await
        .unwrap();

    assert_eq!(sim.settled(started.id).await.outcome, RunOutcome::Succeeded);
    let ids: Vec<_> = std::iter::from_fn(|| endings.try_recv().ok()).collect();
    assert_eq!(ids.len(), 3);
    // One event, so a save whose confirmation was lost cannot be recorded twice.
    assert!(ids.iter().all(|id| *id == ids[0]));
}

#[tokio::test]
async fn a_run_can_finish_while_its_activity_cannot_be_saved() {
    let f = Fixture::new().await;
    let work = f.dir.path().join("simulation");
    let (provider, mut reports) = SimulatedProvider::new(config(&work, Scenario::Talkative, LONG));
    let service = Arc::new(SessionService::new(f.repo.clone(), provider));
    let broken = Arc::new(AtomicBool::new(true));
    let saved = Arc::new(Mutex::new(vec![]));
    let printing = Arc::new(tokio::sync::Notify::new());
    let (saving, failing, kept) = (service.clone(), broken.clone(), saved.clone());
    let refused = printing.clone();
    tokio::spawn(async move {
        while let Some(report) = reports.recv().await {
            let result = if failing.load(Ordering::Acquire) {
                refused.notify_one();
                Err(SessionError::Storage)
            } else {
                let payloads = report.events.iter().map(|e| e.payload.clone());
                kept.lock().unwrap().extend(payloads);
                saving
                    .ingest(report.session_id, report.run_id, report.events, now())
                    .await
            };
            let _ = report.recorded.send(result);
        }
    });
    let sim = Sim { f, work, service };
    let started = sim.start().await;
    // Before the process runs, its folder looks as unused as after it has ended.
    tokio::time::timeout(LONG, printing.notified())
        .await
        .unwrap();
    assert_no_process_left(&sim.folder(started.run_id)).await;
    assert!(!sim.f.snapshot(started.id).await.session.state.is_settled());

    broken.store(false, Ordering::Release);
    assert_eq!(sim.settled(started.id).await.outcome, RunOutcome::Succeeded);
    let saved = saved.lock().unwrap();
    let lines: Vec<usize> = saved
        .iter()
        .filter_map(|payload| match payload {
            SessionEventPayload::OutputAdded { text } => text.split_once(' ')?.0.parse().ok(),
            _ => None,
        })
        .collect();
    assert_eq!(lines, (0..TALKATIVE_LINES).collect::<Vec<_>>());
    assert!(matches!(
        saved[saved.len() - 2..],
        [
            SessionEventPayload::UsageReported { .. },
            SessionEventPayload::StateChanged { .. }
        ]
    ));
}

/// Not a test of its own: the process that the next test kills.
#[tokio::test]
#[ignore = "started by killing_the_host_ends_its_processes"]
async fn host() {
    let sim = Sim::new(Scenario::Normal).await;
    let started = sim.start().await;
    sim.pending().await;
    println!("\nFOLDER {}", sim.folder(started.run_id).display());
    std::future::pending::<()>().await;
}

#[tokio::test]
async fn killing_the_host_ends_its_processes() {
    let temp = tempfile::tempdir().unwrap();
    let mut host = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "host", "--nocapture"])
        .env("TEMP", temp.path())
        .env("TMP", temp.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(host.stdout.take().unwrap()).lines();
    let folder = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let line = lines.next_line().await.unwrap().expect("host ended early");
            if let Some(folder) = line.strip_prefix("FOLDER ") {
                return PathBuf::from(folder);
            }
        }
    })
    .await
    .unwrap();
    assert!(in_use(&folder));
    host.kill().await.unwrap();
    assert_no_process_left(&folder).await;
}

async fn assert_unknown_after_one_answer(scenario: Scenario) -> (Sim, CodingSession) {
    let sim = Sim::new(scenario).await;
    let started = sim.start().await;
    let pending = sim.pending().await;
    let answered = sim.send(started.id, reply(&pending, Decision::Once)).await;
    let confirmed = scenario == Scenario::ServingLost;
    assert_eq!(answered.is_ok(), confirmed, "{answered:?}");
    // The simulator claims success, but Devpulse cannot vouch for it.
    let done = sim.settled(started.id).await;
    assert_eq!(
        (&done.state, &done.outcome),
        (&SessionState::Interrupted, &RunOutcome::Unknown)
    );
    assert!(sim.f.repo.list_approvals().await.unwrap().is_empty());
    assert_no_process_left(&sim.folder(started.run_id)).await;
    (sim, done)
}

#[tokio::test]
async fn an_unconfirmed_answer_ends_the_run_with_an_unknown_outcome() {
    let (sim, done) = assert_unknown_after_one_answer(Scenario::UnconfirmedAnswer).await;
    sim.assert_untouched(done.run_id);
    let approval = sim.f.snapshot(done.id).await.approvals.remove(0);
    assert_eq!(approval.state, ApprovalState::Unavailable);
}

#[tokio::test]
async fn a_run_cannot_succeed_once_approvals_are_no_longer_served() {
    assert_unknown_after_one_answer(Scenario::ServingLost).await;
}

#[tokio::test]
async fn an_unfinished_launch_leaves_no_process_after_a_stop_or_a_timeout() {
    for stop in [true, false] {
        let sim = Sim::new(Scenario::HangLaunch).await;
        let launch = sim.service.execute(
            sim.f.project,
            Some(sim.f.task),
            None,
            Uuid::new_v4(),
            start("Explain"),
            now(),
        );
        let act = async {
            let session = eventually("a process to exist", || async {
                let sessions = sim.f.repo.list_sessions(sim.f.project, None).await.unwrap();
                let exists = sim.service.provider.processes().unwrap() > 0;
                exists.then(|| sessions.into_iter().next().unwrap())
            })
            .await;
            if stop {
                let stopped = sim.send(session.id, CommandKind::Stop).await.unwrap();
                assert_eq!(stopped.outcome, RunOutcome::Cancelled);
                assert_eq!(sim.service.provider.processes().unwrap(), 0);
            }
            session
        };
        let (launched, session) = tokio::join!(launch, act);
        assert!(launched.is_err());
        let ended = sim.settled(session.id).await;
        assert_eq!(ended.state, SessionState::Interrupted);
        let expected = if stop {
            RunOutcome::Cancelled
        } else {
            // Ended by Devpulse; left alone, the simulator would report its own failure.
            RunOutcome::Unknown
        };
        assert_eq!(ended.outcome, expected);
        assert_eq!(sim.service.provider.processes().unwrap(), 0);
        assert_no_process_left(&sim.folder(session.run_id)).await;
        sim.assert_untouched(session.run_id);
    }
}
