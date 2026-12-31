//! Every command reaches the provider that the session belongs to, and Claude can be used only
//! while its gate is open. A fake CLI takes the place of Claude Code.
#![cfg(windows)]
#[path = "support/claude.rs"]
#[allow(dead_code)]
mod claude;
#[path = "../src/session_runtime.rs"]
#[allow(dead_code)]
mod session_runtime;
#[path = "../../crates/devpulse-adapters/tests/support/mod.rs"]
mod support;

use claude::{IDLE_FAILED, SUCCEEDED, World, ending, eventually, limits, run_folders};
use devpulse_core::*;
use devpulse_desktop::{
    claude_provider::{ClaudeAdapter, ClaudeConfig, CliSource, installed_readiness},
    claude_readiness::{ClaudeReadiness, ReadinessState},
    run_slots::RunSlots,
    run_supervisor::{SupervisedProvider, SupervisorConfig},
    session_hub::{LIVE_CLAUDE, ProviderService, SessionHub, Target, is_open},
    simulated_provider::{Scenario, SimulatedProvider, SimulationConfig},
};
use std::{
    ffi::OsStr,
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use support::{Interposed, ScriptedProvider};
use tokio::sync::mpsc;
use uuid::Uuid;

use SessionProviderKind::{Claude, Simulation};

const PROJECT_BUSY: &str =
    "Claude is already working in this project. Wait until it is done, or stop it first.";
const APP_BUSY: &str =
    "Claude is already working in three projects. Wait until one is done, or stop it first.";

type Service = Arc<ProviderService<Interposed>>;
type Provider = (Box<dyn SessionProvider>, Option<mpsc::Receiver<RunReport>>);

struct App {
    world: World,
    repo: Interposed,
    services: Vec<Service>,
    hub: SessionHub<Interposed>,
    checks: Arc<AtomicUsize>,
    runs: Vec<RunSlots>,
}

fn scripted(claude: bool) -> (ScriptedProvider, Provider) {
    let provider = ScriptedProvider::durable();
    provider.script(|s| s.claude = claude);
    (provider.clone(), (Box::new(provider), None))
}

fn simulation(world: &World, slots: &RunSlots) -> Provider {
    let config = SimulationConfig {
        simulator: env!("CARGO_BIN_EXE_devpulse-simulated-provider").into(),
        helper: env!("CARGO_BIN_EXE_devpulse-approvals").into(),
        work: world.work.with_file_name("simulated"),
        scenario: Scenario::Normal,
        approval_deadline: claude::LONG,
    };
    let (provider, reports) = SimulatedProvider::counting(config, slots.clone());
    (Box::new(provider), Some(reports))
}

fn fake_claude(
    world: &World,
    slots: &RunSlots,
    change: impl FnOnce(&mut ClaudeConfig),
) -> Provider {
    let mut config = claude::config(&world.repo, &world.work);
    change(&mut config);
    let limits = SupervisorConfig {
        slots: slots.clone(),
        ..limits()
    };
    let (provider, reports) = SupervisedProvider::with_adapter(ClaudeAdapter::new(config), limits);
    (Box::new(provider), Some(reports))
}

impl App {
    /// The gate is open, and every project has consent for both providers.
    async fn new(projects: usize, connect: impl FnOnce(&World) -> Vec<Provider>) -> Self {
        let world = World::with(projects, limits(), |_| {}).await;
        let repo = Interposed::new(&world.repo);
        let mut services = vec![];
        for (provider, reports) in connect(&world) {
            let service = Arc::new(SessionService::awaiting_recovery(repo.clone(), provider));
            if let Some(reports) = reports {
                let service = Arc::downgrade(&service);
                tokio::spawn(session_runtime::record_reports(service, reports, |_| {}));
            }
            services.push(service);
        }
        let checks = Arc::new(AtomicUsize::new(0));
        let hub = hub(&repo, &services, true, &checks, &[]);
        let app = Self {
            world,
            repo,
            services,
            hub,
            checks,
            runs: vec![],
        };
        for project in 0..projects {
            app.enable(project, Simulation, true, 0).await.unwrap();
        }
        app
    }

    /// Both providers with their real processes.
    async fn running(projects: usize) -> Self {
        let runs = [RunSlots::unlimited(), RunSlots::limited()];
        let mut app = Self::new(projects, |world| {
            vec![
                simulation(world, &runs[0]),
                fake_claude(world, &runs[1], |_| {}),
            ]
        })
        .await;
        app.runs = runs.into();
        app.hub = hub(&app.repo, &app.services, true, &app.checks, &app.runs);
        app
    }

    /// Devpulse starts again, with providers that know nothing.
    fn restarted(self, providers: Vec<Box<dyn SessionProvider>>) -> Self {
        let restarted = |provider| {
            let service = SessionService::awaiting_recovery(self.repo.clone(), provider);
            Arc::new(service)
        };
        let services: Vec<Service> = providers.into_iter().map(restarted).collect();
        Self {
            hub: hub(&self.repo, &services, true, &self.checks, &[]),
            services,
            runs: vec![],
            ..self
        }
    }

    fn close_gate(&mut self) {
        self.hub = hub(&self.repo, &self.services, false, &self.checks, &self.runs);
    }

    fn project(&self, project: usize) -> Uuid {
        self.world.projects[project].id
    }

    async fn enable(
        &self,
        project: usize,
        provider: SessionProviderKind,
        enabled: bool,
        version: i64,
    ) -> Result<Option<SessionGrant>, SessionError> {
        let id = self.project(project);
        let stored = self.world.repo.project(id).await.unwrap().unwrap();
        let root = stored.root_path.to_str().unwrap().into();
        if !enabled {
            return self.hub.disable(id, provider).await.map(|()| None);
        }
        let confirmed = async { Ok(Some((root, ()))) };
        self.hub.enable(id, provider, version, confirmed).await
    }

    async fn start_with(
        &self,
        project: usize,
        provider: SessionProviderKind,
        key: Uuid,
        prompt: &str,
    ) -> Result<CodingSession, SessionError> {
        let task_id = self.world.projects[project].task;
        let target = Target::New { provider, task_id };
        let kind = support::start(prompt);
        self.hub
            .execute(self.project(project), target, key, kind, || {})
            .await
    }

    async fn start(
        &self,
        project: usize,
        provider: SessionProviderKind,
        prompt: &str,
    ) -> CodingSession {
        let started = self.start_with(project, provider, Uuid::new_v4(), prompt);
        started.await.unwrap()
    }

    async fn send(
        &self,
        session: &CodingSession,
        kind: CommandKind,
    ) -> Result<CodingSession, SessionError> {
        let target = Target::Session(session.id);
        self.hub
            .execute(session.project_id, target, Uuid::new_v4(), kind, || {})
            .await
    }

    async fn stop(&self, session: &CodingSession) {
        let stopped = self.send(session, CommandKind::Stop).await.unwrap();
        assert_eq!(stopped.outcome, RunOutcome::Cancelled);
    }

    async fn reply(
        &self,
        approval: &SessionApproval,
        key: Uuid,
        decision: Decision,
    ) -> Result<ReplyOutcome, SessionError> {
        let (project, session) = (approval.project_id, approval.session_id);
        let (id, revision) = (approval.id, approval.revision);
        self.hub
            .reply(project, session, id, revision, key, decision, || {})
            .await
    }

    async fn sessions(&self, project: usize) -> Vec<CodingSession> {
        let listed = self.world.repo.list_sessions(self.project(project), None);
        listed.await.unwrap()
    }

    async fn consent(&self, provider: SessionProviderKind) -> Option<SessionGrant> {
        self.world
            .repo
            .grant(self.project(0), provider)
            .await
            .unwrap()
    }
}

fn hub(
    repo: &Interposed,
    services: &[Service],
    open: bool,
    checks: &Arc<AtomicUsize>,
    runs: &[RunSlots],
) -> SessionHub<Interposed> {
    let checks = checks.clone();
    let check = move || -> std::pin::Pin<Box<dyn Future<Output = ClaudeReadiness> + Send>> {
        checks.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { ReadinessState::NotSignedIn.into() })
    };
    let services = services.to_vec();
    SessionHub::new(repo.clone(), services, open, Box::new(check), runs.to_vec())
}

// Routing

#[tokio::test]
async fn a_session_always_uses_the_provider_that_created_it() {
    let (simulation, first) = scripted(false);
    let (claude, second) = scripted(true);
    let app = App::new(1, |_| vec![first, second]).await;
    let simulated = app.start(0, Simulation, "Explain").await;
    assert_eq!((simulation.effects(), claude.effects()), (1, 0));
    let key = Uuid::new_v4();
    let real = app.start_with(0, Claude, key, "Explain").await.unwrap();
    assert_eq!((simulation.effects(), claude.effects()), (1, 1));
    assert_eq!((simulated.provider, real.provider), (Simulation, Claude));
    // A key belongs to its provider too.
    assert_eq!(
        app.start_with(0, Simulation, key, "Explain").await,
        Err(SessionError::Conflict)
    );

    for (session, own, other) in [
        (&simulated, &simulation, &claude),
        (&real, &claude, &simulation),
    ] {
        let untouched = other.effects();
        let waiting = app.world.asked(session).await;
        let outcome = app.reply(&waiting, Uuid::new_v4(), Decision::Once).await;
        assert_eq!(outcome, Ok(ReplyOutcome::Applied));
        let resumed = app.send(session, support::resume("Go on")).await.unwrap();
        assert_eq!(resumed.provider, session.provider);
        app.stop(session).await;
        assert_eq!((own.effects(), other.effects()), (4, untouched));
    }
}

#[tokio::test]
async fn a_session_of_another_project_is_not_found() {
    let (provider, simulation) = scripted(false);
    let app = App::new(2, |_| vec![simulation]).await;
    let mut session = app.start(0, Simulation, "Explain").await;
    session.project_id = app.project(1);
    let stopped = app.send(&session, CommandKind::Stop).await;
    assert_eq!(stopped, Err(SessionError::NotFound));
    let deleted = app.hub.delete(session.project_id, session.id).await;
    assert_eq!(deleted, Err(SessionError::NotFound));
    assert_eq!(provider.effects(), 1);
}

#[tokio::test]
async fn simulation_works_when_claude_is_not_installed() {
    let runs = [RunSlots::unlimited(), RunSlots::limited()];
    let app = App::new(1, |world| {
        let missing = world.work.with_file_name("missing.exe");
        let change = |config: &mut ClaudeConfig| config.cli = CliSource::Test(missing);
        vec![
            simulation(world, &runs[0]),
            fake_claude(world, &runs[1], change),
        ]
    })
    .await;
    let refused = app.start(0, Claude, "hello").await;
    assert_eq!(ending(&refused), IDLE_FAILED);
    assert_eq!(
        app.world.errors(&refused).await,
        ["Claude Code was not found on this computer."]
    );

    let session = app.start(0, Simulation, "Explain").await;
    let waiting = app.world.asked(&session).await;
    let outcome = app.reply(&waiting, Uuid::new_v4(), Decision::Once).await;
    assert_eq!(outcome, Ok(ReplyOutcome::Applied));
    assert_eq!(ending(&app.world.settled(&session).await), SUCCEEDED);
}

#[tokio::test]
async fn stopping_a_project_stops_both_providers_even_if_one_fails() {
    let (simulation, first) = scripted(false);
    let (claude, second) = scripted(true);
    let app = App::new(2, |_| vec![first, second]).await;
    for provider in [Simulation, Claude] {
        app.start(0, provider, "Explain").await;
    }
    let other = app.start(1, Simulation, "Explain").await;
    simulation.script(|s| s.fail_before = true);
    assert_eq!(
        app.hub.stop_project(app.project(0)).await,
        Err(SessionError::Unavailable)
    );
    let state = |sessions: Vec<CodingSession>, provider| {
        let mut sessions = sessions.into_iter();
        sessions.find(|s| s.provider == provider).unwrap().state
    };
    let sessions = app.sessions(0).await;
    assert_eq!(state(sessions.clone(), Claude), SessionState::Interrupted);
    assert_eq!(state(sessions, Simulation), SessionState::Unknown);
    assert_eq!(claude.effects(), 2);

    simulation.script(|s| s.fail_before = false);
    app.hub.stop_project(app.project(0)).await.unwrap();
    assert!(app.sessions(0).await.iter().all(|s| s.state.is_settled()));
    assert!(!app.world.session(&other).await.state.is_settled());
}

// The gate

#[test]
fn the_gate_opens_only_in_an_isolated_debug_build() {
    let set = Some(OsStr::new("C:/scratch"));
    let one = Some(OsStr::new("1"));
    assert!(is_open(false, true, set, one));
    for (debug, folder, requested) in [
        // A release build ignores both variables.
        (false, set, one),
        (true, None, one),
        (true, Some(OsStr::new("")), one),
        (true, set, None),
        (true, set, Some(OsStr::new(""))),
        (true, set, Some(OsStr::new("0"))),
        (true, set, Some(OsStr::new("true"))),
    ] {
        assert!(!is_open(false, debug, folder, requested));
        assert!(is_open(true, debug, folder, requested));
    }
    const { assert!(!LIVE_CLAUDE, "opening the gate is a decision of its own") };
}

#[tokio::test]
async fn a_closed_gate_refuses_claude_consent_start_and_resume() {
    let (provider, claude) = scripted(true);
    let mut app = App::new(1, |_| vec![scripted(false).1, claude]).await;
    let session = app.start(0, Claude, "Explain").await;
    app.stop(&session).await;
    let consent = app.consent(Claude).await;
    let (effects, stored) = (provider.effects(), app.sessions(0).await);
    app.close_gate();

    let gate_closed = SessionError::GateClosed;
    let started = app.start_with(0, Claude, Uuid::new_v4(), "Explain").await;
    assert_eq!(started, Err(gate_closed.clone()));
    let resumed = app.send(&session, support::resume("Go on")).await;
    assert_eq!(resumed, Err(gate_closed.clone()));
    let enabled = app.enable(0, Claude, true, CLAUDE_DISCLOSURE_VERSION).await;
    assert_eq!(enabled, Err(gate_closed));

    assert_eq!(provider.effects(), effects);
    assert_eq!(app.sessions(0).await, stored);
    assert_eq!(app.consent(Claude).await, consent);
    app.start(0, Simulation, "Explain").await;
}

#[tokio::test]
async fn stop_and_history_work_with_the_gate_closed() {
    let mut app = App::running(1).await;
    let session = app.start(0, Claude, "silent").await;
    app.close_gate();
    app.stop(&session).await;
    eventually("the run folder to be removed", || async {
        (run_folders(&app.world.work) == 0).then_some(())
    })
    .await;

    let project = app.project(0);
    assert!(!app.world.history(&session).await.is_empty());
    let prompts = app.world.repo.prompts(project, session.id, None, 10).await;
    assert_eq!(prompts.unwrap().prompts[0].text, "silent");
    assert_eq!(app.enable(0, Claude, false, 0).await, Ok(None));
    app.hub.delete(project, session.id).await.unwrap();
    assert_eq!(app.sessions(0).await, []);
}

#[tokio::test]
async fn a_closed_gate_never_looks_at_the_installed_claude() {
    let mut app = App::new(1, |_| vec![scripted(true).1]).await;
    assert_eq!(app.hub.readiness().await.state, ReadinessState::NotSignedIn);
    assert_eq!(app.checks.load(Ordering::SeqCst), 1);
    app.close_gate();
    let readiness = app.hub.readiness().await;
    assert_eq!(readiness.state, ReadinessState::GateClosed);
    assert_eq!(readiness.version, None);
    assert_eq!(app.checks.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_missing_helper_is_reported_before_claude_is_looked_for() {
    let world = World::new().await;
    let helper = world.work.with_file_name("missing.exe");
    let readiness = installed_readiness(&world.repo, &helper, world.dir.path()).await;
    assert_eq!(readiness, ReadinessState::HelperMissing.into());
}

// Consent

#[tokio::test]
async fn enabling_claude_does_not_enable_the_simulation_or_sharing() {
    let app = App::new(1, |_| vec![scripted(false).1, scripted(true).1]).await;
    for provider in [Simulation, Claude] {
        assert_eq!(app.enable(0, provider, false, 0).await, Ok(None));
    }
    let enabled = app.enable(0, Claude, true, CLAUDE_DISCLOSURE_VERSION).await;
    assert_eq!(enabled.unwrap().unwrap().provider, Claude);
    assert_eq!(app.consent(Simulation).await, None);
    let sharing = app.world.repo.get_project_agent_sharing(app.project(0));
    assert!(!sharing.await.unwrap());
    let started = app.start_with(0, Simulation, Uuid::new_v4(), "Explain");
    assert_eq!(started.await, Err(SessionError::ConsentRequired));
}

#[tokio::test]
async fn a_wrong_disclosure_is_refused_and_keeps_the_consent_as_it_is() {
    let app = App::new(1, |_| vec![scripted(false).1, scripted(true).1]).await;
    let session = app.start(0, Claude, "Explain").await;
    let waiting = app.world.asked(&session).await;
    let consent = app.consent(Claude).await;
    assert!(consent.is_some());
    for version in [0, CLAUDE_DISCLOSURE_VERSION + 1] {
        let refused = app.enable(0, Claude, true, version).await;
        assert_eq!(refused, Err(SessionError::DisclosureOutdated));
    }
    assert_eq!(app.consent(Claude).await, consent);
    assert_eq!(app.world.asked(&session).await, waiting);

    app.enable(0, Claude, false, 0).await.unwrap();
    let refused = app.enable(0, Claude, true, 0).await;
    assert_eq!(refused, Err(SessionError::DisclosureOutdated));
    assert_eq!(app.consent(Claude).await, None);
}

#[tokio::test]
async fn consent_that_the_user_does_not_confirm_is_not_given() {
    let mut app = App::new(1, |_| vec![scripted(false).1, scripted(true).1]).await;
    app.enable(0, Claude, false, 0).await.unwrap();
    let project = app.project(0);
    let version = CLAUDE_DISCLOSURE_VERSION;
    let declined = async { Ok(None::<(String, ())>) };
    let enabled = app.hub.enable(project, Claude, version, declined).await;
    assert_eq!(enabled, Ok(None));
    assert_eq!(app.consent(Claude).await, None);

    // The question showed a folder that is no longer the one of the project.
    let moved = async { Ok(Some((r"C:\elsewhere".to_owned(), ()))) };
    let enabled = app.hub.enable(project, Claude, version, moved).await;
    assert_eq!(enabled, Err(SessionError::NotTrusted));
    assert_eq!(app.consent(Claude).await, None);

    let unasked = || async { panic!("the user was asked") };
    let refused = app
        .hub
        .enable::<()>(project, Claude, version + 1, unasked());
    assert_eq!(refused.await, Err(SessionError::DisclosureOutdated));
    app.close_gate();
    let refused = app.hub.enable::<()>(project, Claude, version, unasked());
    assert_eq!(refused.await, Err(SessionError::GateClosed));
}

#[tokio::test]
async fn withdrawing_consent_stops_only_that_provider() {
    let app = App::new(1, |_| vec![scripted(false).1, scripted(true).1]).await;
    let simulated = app.start(0, Simulation, "Explain").await;
    let real = app.start(0, Claude, "Explain").await;
    assert_eq!(app.enable(0, Claude, false, 0).await, Ok(None));
    assert!(app.world.session(&real).await.state.is_settled());
    assert!(!app.world.session(&simulated).await.state.is_settled());
}

// Recovery

#[tokio::test]
async fn a_failed_claude_recovery_does_not_block_the_simulation() {
    // In both orders, because the first to fail must not end the pass.
    for claude_first in [false, true] {
        let mut providers = vec![scripted(false).1, scripted(true).1];
        if claude_first {
            providers.reverse();
        }
        let app = App::new(1, |_| providers).await;
        let real = app.start(0, Claude, "Explain").await;
        let simulated = app.start(0, Simulation, "Explain").await;

        let mut providers = vec![scripted(false).1.0, scripted(true).1.0];
        if claude_first {
            providers.reverse();
        }
        let app = app.restarted(providers);
        app.repo.break_recovery_of(Some(Claude));
        assert!(app.hub.recover(chrono::Utc::now()).await.is_err());
        assert!(app.world.session(&simulated).await.state.is_settled());
        assert!(app.hub.ensure_recovered().await.is_err());

        let next = app.start(0, Simulation, "Explain").await;
        let blocked = app.start_with(0, Claude, Uuid::new_v4(), "Explain").await;
        assert_eq!(blocked, Err(SessionError::Recovering));
        // The old request of Claude is not offered.
        assert_eq!(app.world.repo.list_approvals().await.unwrap().len(), 2);
        let offered = app.hub.approvals().await.unwrap();
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].session_id, next.id);

        app.repo.break_recovery_of(None);
        app.hub.ensure_recovered().await.unwrap();
        assert!(app.world.session(&real).await.state.is_settled());
        app.start(0, Claude, "Explain").await;
        assert_eq!(app.hub.approvals().await.unwrap().len(), 2);
    }
}

// Limits

#[tokio::test]
async fn a_project_has_one_live_run_of_claude() {
    let app = App::running(1).await;
    let first = app.start(0, Claude, "silent").await;
    let second = app.start(0, Claude, "hello").await;
    assert_eq!(ending(&second), IDLE_FAILED);
    assert_eq!(app.world.errors(&second).await, [PROJECT_BUSY]);
    app.stop(&first).await;
    // Nothing was lost: it can go on now.
    app.send(&second, support::resume("hello")).await.unwrap();
    assert_eq!(ending(&app.world.settled(&second).await), SUCCEEDED);
}

#[tokio::test]
async fn the_app_has_three_live_runs_of_claude() {
    let app = App::running(4).await;
    let mut live = vec![];
    for project in 0..3 {
        live.push(app.start(project, Claude, "silent").await);
    }
    let fourth = app.start(3, Claude, "hello").await;
    assert_eq!(ending(&fourth), IDLE_FAILED);
    assert_eq!(app.world.errors(&fourth).await, [APP_BUSY]);
    for session in &live {
        app.stop(session).await;
    }
}

#[tokio::test]
async fn the_simulation_neither_has_a_limit_nor_counts_for_claude() {
    let app = App::running(1).await;
    let mut live = vec![];
    for _ in 0..4 {
        live.push(app.start(0, Simulation, "Explain").await);
    }
    live.push(app.start(0, Claude, "silent").await);
    live.push(app.start(0, Simulation, "Explain").await);
    for session in &live {
        let now = app.world.session(session).await;
        assert!(!now.state.is_settled(), "{:?}", ending(&now));
        app.stop(session).await;
    }
}

// Sessions that cannot be read

#[tokio::test]
async fn stopping_a_project_stops_what_can_be_read_and_reports_the_rest() {
    let app = App::new(1, |_| vec![scripted(false).1, scripted(true).1]).await;
    let lost = app.start(0, Claude, "Explain").await;
    let others = [
        app.start(0, Claude, "Explain").await,
        app.start(0, Simulation, "Explain").await,
    ];
    app.repo.lose(&lost, SessionError::Storage);
    let stopped = app.hub.stop_project(app.project(0)).await;
    assert_eq!(stopped, Err(SessionError::Storage));
    for session in &others {
        assert!(app.world.session(session).await.state.is_settled());
    }
}

#[tokio::test]
async fn a_session_that_cannot_be_read_blocks_quit_only_while_something_runs() {
    let app = App::running(1).await;
    assert!(app.hub.may_quit().await);
    for (provider, prompt) in [(Claude, "silent"), (Simulation, "Explain")] {
        let session = app.start(0, provider, prompt).await;
        assert!(!app.hub.may_quit().await);
        app.repo.lose(&session, SessionError::Storage);
        assert!(!app.hub.may_quit().await, "its run is live");

        app.repo.find_again(&session);
        app.stop(&session).await;
        eventually("the run to be gone", || async {
            app.hub.may_quit().await.then_some(())
        })
        .await;
    }
}

#[tokio::test]
async fn a_stale_session_that_cannot_be_read_does_not_block_quit() {
    // No run is live, because the process that had it is gone.
    let app = App::new(1, |_| vec![scripted(true).1]).await;
    let session = app.start(0, Claude, "Explain").await;
    assert!(!app.hub.may_quit().await);
    app.repo.lose(&session, SessionError::Storage);
    assert!(app.hub.may_quit().await);
}

#[tokio::test]
async fn a_session_deleted_meanwhile_does_not_hide_other_requests() {
    let app = App::new(1, |_| vec![scripted(false).1, scripted(true).1]).await;
    let gone = app.start(0, Claude, "Explain").await;
    let app = app.restarted(vec![scripted(false).1.0, scripted(true).1.0]);
    app.repo.break_recovery_of(Some(Claude));
    assert!(app.hub.recover(chrono::Utc::now()).await.is_err());
    let session = app.start(0, Simulation, "Explain").await;
    app.repo.lose(&gone, SessionError::NotFound);
    let offered = app.hub.approvals().await.unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].session_id, session.id);
}

#[tokio::test]
async fn an_unreadable_session_hides_only_its_own_request_but_a_storage_error_is_reported() {
    let app = App::new(1, |_| vec![scripted(false).1, scripted(true).1]).await;
    app.start(0, Claude, "Explain").await;
    let app = app.restarted(vec![scripted(false).1.0, scripted(true).1.0]);
    app.repo.break_recovery_of(Some(Claude));
    assert!(app.hub.recover(chrono::Utc::now()).await.is_err());
    let unreadable = app.start(0, Simulation, "Explain").await;
    let session = app.start(0, Simulation, "Explain").await;
    assert_eq!(app.hub.approvals().await.unwrap().len(), 2);

    app.repo.lose(&unreadable, SessionError::Storage);
    let offered = app.hub.approvals().await.unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].session_id, session.id);

    // Never "nothing waiting" because the database was busy for a moment.
    app.repo.break_listing(true);
    assert_eq!(app.hub.approvals().await, Err(SessionError::Storage));
    app.repo.break_listing(false);
    assert_eq!(app.hub.approvals().await.unwrap().len(), 1);
}

// Retention

#[tokio::test]
async fn expired_sessions_are_removed_although_recovery_failed() {
    let app = App::new(1, |_| vec![scripted(true).1]).await;
    let session = app.start(0, Claude, "Explain").await;
    app.stop(&session).await;
    let active = app.start(0, Claude, "Explain").await;
    let app = app.restarted(vec![scripted(true).1.0]);
    app.repo.break_recovery_of(Some(Claude));
    let later = chrono::Utc::now() + chrono::TimeDelta::days(31);
    assert!(app.hub.start(later).await.is_err());
    let left = app.world.repo.list_sessions(app.project(0), None).await;
    assert_eq!(left, Ok(vec![active]));
}

#[tokio::test]
async fn expired_sessions_are_removed_once_the_storage_works_again() {
    let app = App::new(1, |_| vec![scripted(true).1]).await;
    let session = app.start(0, Claude, "Explain").await;
    app.stop(&session).await;
    app.repo.break_listing(true);
    let later = || chrono::Utc::now() + chrono::TimeDelta::days(31);
    let removals = AtomicUsize::new(0);
    let removed = || {
        removals.fetch_add(1, Ordering::SeqCst);
    };
    let every = std::time::Duration::from_millis(10);
    let checking = app.hub.keep_removing_expired(every, later, removed);
    let test = async {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let left = app.world.repo.list_sessions(app.project(0), None).await;
        assert_eq!(left.unwrap().len(), 1);
        assert_eq!(removals.load(Ordering::SeqCst), 0);
        app.repo.break_listing(false);
        eventually("the old session to be removed", || async {
            (removals.load(Ordering::SeqCst) == 1).then_some(())
        })
        .await;
    };
    tokio::select! {
        () = checking => unreachable!("it never ends"),
        () = test => {}
    }
    let left = app.world.repo.list_sessions(app.project(0), None).await;
    assert_eq!(left, Ok(vec![]));
}

// Removing a project

#[tokio::test]
async fn removing_a_project_ends_its_sessions_and_lets_none_start_meanwhile() {
    let app = App::new(2, |_| vec![scripted(false).1, scripted(true).1]).await;
    let project = app.project(0);
    assert!(!app.hub.has_active(project).await);
    app.start(0, Claude, "Explain").await;
    assert!(app.hub.has_active(project).await);
    assert!(!app.hub.has_active(app.project(1)).await);
    app.start(0, Simulation, "Explain").await;

    let starts = |kind: &CommandKind| matches!(kind, CommandKind::Start { .. });
    let (reached, go) = app.repo.hold_next(starts, false);
    let start = app.start_with(0, Simulation, Uuid::new_v4(), "Explain");
    let remove = async {
        reached.notified().await;
        let ended = app.hub.end_project(project).await;
        assert_eq!((ended.consent, ended.stopped), (Ok(()), Ok(())));
        go.notify_one();
    };
    let (started, ()) = tokio::join!(start, remove);
    assert_eq!(started, Err(SessionError::ConsentRequired));
    assert_eq!(app.consent(Simulation).await, None);
    assert_eq!(app.consent(Claude).await, None);
    assert!(!app.hub.has_active(project).await);
    app.world.repo.remove_project(project).await.unwrap();
}

#[tokio::test]
async fn ending_a_project_tells_a_failed_stop_from_consent_that_was_not_withdrawn() {
    let (simulation, first) = scripted(false);
    let app = App::new(1, |_| vec![first, scripted(true).1]).await;
    app.start(0, Simulation, "Explain").await;
    simulation.script(|s| s.fail_before = true);
    let ended = app.hub.end_project(app.project(0)).await;
    assert_eq!(ended.consent, Ok(()));
    assert_eq!(ended.stopped, Err(SessionError::Unavailable));
    assert_eq!(app.consent(Simulation).await, None);

    // Nothing can be stored for a project that does not exist.
    let ended = app.hub.end_project(Uuid::new_v4()).await;
    assert_eq!(ended.consent, Err(SessionError::NotFound));
}

// Replies

#[tokio::test]
async fn a_reply_says_what_became_of_it_and_repeating_it_says_the_same() {
    let app = App::running(3).await;
    for (project, decision, expected) in [
        (0, Decision::Once, ReplyOutcome::Applied),
        (1, Decision::Reject, ReplyOutcome::Denied),
        (
            2,
            Decision::Once,
            ReplyOutcome::NotApplied {
                reason: WithdrawnReason::TargetChanged,
            },
        ),
    ] {
        let session = app.start(project, Claude, "edit").await;
        let waiting = app.world.asked(&session).await;
        let file = app.world.projects[project].folder.join("example.txt");
        let changed = expected != ReplyOutcome::Applied && expected != ReplyOutcome::Denied;
        if changed {
            fs::write(&file, "status: changed elsewhere\n").unwrap();
        }
        let key = Uuid::new_v4();
        let outcome = app.reply(&waiting, key, decision.clone()).await;
        assert_eq!(outcome, Ok(expected.clone()));
        app.world.settled(&session).await;
        let repeated = app.reply(&waiting, key, decision).await;
        assert_eq!(repeated, Ok(expected.clone()));
        let content = app.world.file_of(project);
        match expected {
            ReplyOutcome::Applied => assert_eq!(content, "status: reviewed\n"),
            ReplyOutcome::Denied => assert_eq!(content, claude::ORIGINAL),
            _ => assert_eq!(content, "status: changed elsewhere\n"),
        }
    }
}

#[tokio::test]
async fn a_reply_whose_result_is_not_known_is_an_error() {
    let (provider, simulation) = scripted(false);
    let app = App::new(1, |_| vec![simulation]).await;
    let session = app.start(0, Simulation, "Explain").await;
    let waiting = app.world.asked(&session).await;
    provider.script(|s| s.lose_ack = true);
    let key = Uuid::new_v4();
    let lost = app.reply(&waiting, key, Decision::Once).await;
    assert_eq!(lost, Err(SessionError::Unavailable));
    let repeated = app.reply(&waiting, key, Decision::Once).await;
    assert_eq!(repeated, Err(SessionError::Conflict));
}

#[tokio::test]
async fn a_late_reply_says_that_the_request_had_expired() {
    let app = App::new(1, |world| {
        let limits = SupervisorConfig {
            approval_deadline: std::time::Duration::from_secs(1),
            ..limits()
        };
        let adapter = ClaudeAdapter::new(claude::config(&world.repo, &world.work));
        let (provider, reports) = SupervisedProvider::with_adapter(adapter, limits);
        vec![(Box::new(provider), Some(reports))]
    })
    .await;
    let session = app.start(0, Claude, "edit").await;
    let waiting = app.world.asked(&session).await;
    app.world.settled(&session).await;
    let key = Uuid::new_v4();
    for _ in 0..2 {
        let late = app.reply(&waiting, key, Decision::Once).await;
        let reason = WithdrawnReason::Expired;
        assert_eq!(late, Ok(ReplyOutcome::NotApplied { reason }));
    }
    assert_eq!(app.world.file_of(0), claude::ORIGINAL);
}

// Deletion

#[tokio::test]
async fn only_a_settled_session_can_be_deleted() {
    let app = App::running(1).await;
    let session = app.start(0, Claude, "silent").await;
    let project = app.project(0);
    let deleted = app.hub.delete(project, session.id).await;
    assert_eq!(deleted, Err(SessionError::Conflict));
    assert_eq!(
        app.world.session(&session).await.state,
        SessionState::Running
    );
    app.stop(&session).await;
    app.hub.delete(project, session.id).await.unwrap();
    assert_eq!(app.sessions(0).await, []);
    let gone = app.send(&session, CommandKind::Stop).await;
    assert_eq!(gone, Err(SessionError::NotFound));
}
