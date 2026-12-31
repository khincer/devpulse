//! One decision of the user allows exactly the one change that was shown. A fake CLI asks through
//! the real approval helper, and changes files only after it was allowed.
#![cfg(windows)]
#[path = "../src/session_runtime.rs"]
#[allow(dead_code)]
mod session_runtime;
#[path = "support/claude.rs"]
#[allow(dead_code)]
mod support;

use devpulse_core::*;
use devpulse_desktop::{
    claude_provider::StoredProjects,
    run_supervisor::{APPROVAL_DEADLINE, Refusal, SupervisorConfig},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use support::*;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time::timeout,
};
use uuid::Uuid;

const REVIEWED: &str = "status: reviewed\n";
const PUBLISHED: &str = "status: published\n";

impl World {
    async fn withdrawn(&self, session: &CodingSession) -> Vec<WithdrawnReason> {
        let history = self.history(session).await.into_iter();
        history
            .filter_map(|payload| match payload {
                SessionEventPayload::ApprovalWithdrawn { reason, .. } => Some(reason),
                _ => None,
            })
            .collect()
    }

    /// Why Devpulse denied requests that it never showed.
    async fn refusals(&self, session: &CodingSession) -> Vec<String> {
        let history = self.history(session).await.into_iter();
        history
            .filter_map(|payload| match payload {
                SessionEventPayload::RequestRefused { reason } => Some(reason),
                _ => None,
            })
            .collect()
    }

    async fn decisions(&self, session: &CodingSession) -> Vec<Decision> {
        let history = self.history(session).await.into_iter();
        history
            .filter_map(|payload| match payload {
                SessionEventPayload::ApprovalResolved { decision, .. } => Some(decision),
                _ => None,
            })
            .collect()
    }

    /// Every request that the user was ever shown.
    async fn shown(&self, session: &CodingSession) -> Vec<SessionApproval> {
        let history = self.history(session).await.into_iter();
        history
            .filter_map(|payload| match payload {
                SessionEventPayload::ApprovalAsked { approval } => Some(approval),
                _ => None,
            })
            .collect()
    }

    fn go(&self) {
        fs::write(self.projects[0].folder.join("go"), "").unwrap();
    }

    /// Passes a decision on like the service, but after its own checks of consent and trust.
    async fn deliver(&self, session: &CodingSession, kind: CommandKind) -> Vec<ProviderEvent> {
        let operation = SessionOperation {
            id: Uuid::new_v4(),
            project_id: session.project_id,
            session_id: session.id,
            run_id: session.run_id,
            grant_generation: session.grant_generation,
            key: Uuid::new_v4(),
            kind,
            state: CommandState::Dispatching,
        };
        let provider = &self.service.provider;
        provider.dispatch(operation, session.clone()).await.unwrap()
    }
}

#[tokio::test]
async fn approving_once_applies_only_the_request_that_was_shown() {
    let world = World::new().await;
    let started = world.start("edit").await;
    let asked = world.asked(&started).await;
    assert_eq!(asked.resources, ["example.txt"]);
    assert_eq!(asked.action, "Edit a file");
    let detail = asked.detail.clone().unwrap();
    assert_eq!((&*detail.tool, &*detail.path), ("Edit", "example.txt"));
    assert_eq!(detail.before.as_deref(), Some("draft"));
    assert_eq!(detail.after, "reviewed");
    assert_eq!(world.file(), ORIGINAL);
    let snapshot = world.repo.snapshot(started.project_id, started.id).await;
    assert_eq!(snapshot.unwrap().approvals, std::slice::from_ref(&asked));

    let answered = world.reply(&asked, Decision::Once).await.unwrap();

    assert_eq!(answered.state, SessionState::Running);
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), SUCCEEDED);
    assert_eq!(world.file(), REVIEWED);
    assert_eq!(world.decisions(&started).await, [Decision::Once]);
    // The change itself is only shown while it waits.
    let shown = world.shown(&started).await;
    assert!(shown.len() == 1 && shown[0].detail.is_none());
    world.assert_nothing_left().await;
}

#[tokio::test]
async fn two_edits_need_two_decisions() {
    for (second, end, content) in [
        (Decision::Once, SUCCEEDED, PUBLISHED),
        (Decision::Reject, DENIED, REVIEWED),
    ] {
        let world = World::new().await;
        let started = world.start("two_edits").await;
        let first = world.asked(&started).await;
        world.reply(&first, Decision::Once).await.unwrap();

        let next = world.asked(&started).await;
        assert_ne!(next.id, first.id);
        assert_eq!(next.detail.as_ref().unwrap().after, "published");
        assert_eq!(world.file(), REVIEWED);
        // The first decision is used up.
        let again = world.reply(&first, Decision::Once).await;
        assert_eq!(again, Err(SessionError::Conflict));
        assert_eq!(world.file(), REVIEWED);

        world.reply(&next, second.clone()).await.unwrap();
        assert_eq!(ending(&world.settled(&started).await), end);
        assert_eq!(world.file(), content);
        assert_eq!(world.decisions(&started).await, [Decision::Once, second]);
    }
}

#[tokio::test]
async fn denying_changes_nothing_and_the_run_is_marked_denied() {
    let world = World::new().await;
    let started = world.start("two_edits").await;
    for _ in 0..2 {
        let asked = world.asked(&started).await;
        world.reply(&asked, Decision::Reject).await.unwrap();
    }
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), DENIED);
    assert_eq!(world.file(), ORIGINAL);
    let target = world.projects[0].folder.join("example.txt");
    let history = world.history(&ended).await;
    let finished = |payload: &SessionEventPayload| match payload {
        SessionEventPayload::ToolFinished { call_id, .. } => Some(call_id.clone()),
        _ => None,
    };
    let finished: Vec<String> = history.iter().filter_map(finished).collect();
    assert_eq!(finished, ["toolu_1", "toolu_2"]);
    for call_id in ["toolu_1", "toolu_2"] {
        let started = SessionEventPayload::ToolStarted {
            call_id: call_id.into(),
            tool: "Edit".into(),
            target: target.to_str().unwrap().into(),
        };
        let failed = SessionEventPayload::ToolFinished {
            call_id: call_id.into(),
            outcome: ToolOutcome::Failed,
        };
        assert!(history.contains(&started) && history.contains(&failed));
    }
    world.assert_nothing_left().await;
}

#[tokio::test]
async fn a_file_changed_while_waiting_withdraws_the_request() {
    type Change = fn(&Path);
    let changes: [(&str, Change, Option<&str>); 4] = [
        // The edit would still fit, and the real CLI would apply it.
        (
            "example.txt",
            |file| fs::write(file, "secret\nstatus: draft\n").unwrap(),
            Some("secret\nstatus: draft\n"),
        ),
        (
            "example.txt",
            |file| {
                let other = file.with_extension("other");
                fs::write(&other, ORIGINAL).unwrap();
                fs::rename(other, file).unwrap();
            },
            Some(ORIGINAL),
        ),
        ("example.txt", |file| fs::remove_file(file).unwrap(), None),
        (
            "new.txt",
            |file| fs::write(file, "theirs\n").unwrap(),
            Some("theirs\n"),
        ),
    ];
    for (name, change, left) in changes {
        let world = World::new().await;
        let prompt = if name == "new.txt" { "write" } else { "edit" };
        let started = world.start(prompt).await;
        let asked = world.asked(&started).await;
        let file = world.projects[0].folder.join(name);
        change(&file);

        let answered = world.reply(&asked, Decision::Once).await.unwrap();

        // Known at once, and never stored as an approval.
        assert_eq!(answered.state, SessionState::Running);
        let changed = [WithdrawnReason::TargetChanged];
        assert_eq!(world.withdrawn(&started).await, changed);
        assert_eq!(ending(&world.settled(&started).await), REFUSED);
        assert_eq!(world.withdrawn(&started).await, changed);
        assert!(world.decisions(&started).await.is_empty());
        let snapshot = world.repo.snapshot(started.project_id, started.id).await;
        let approval = snapshot.unwrap().approvals.remove(0);
        assert_eq!(approval.state, ApprovalState::Unavailable);
        assert_eq!(fs::read_to_string(&file).ok().as_deref(), left);
        world.assert_nothing_left().await;
    }
}

#[tokio::test]
async fn a_new_file_is_created_only_after_approval() {
    let world = World::new().await;
    let started = world.start("write").await;
    let asked = world.asked(&started).await;
    let file = world.projects[0].folder.join("new.txt");
    assert!(asked.detail.as_ref().unwrap().creates_file && !file.exists());
    world.reply(&asked, Decision::Once).await.unwrap();
    assert_eq!(ending(&world.settled(&started).await), SUCCEEDED);
    assert_eq!(fs::read_to_string(file).unwrap(), "new\n");
}

#[tokio::test]
async fn an_unanswered_request_expires_after_the_deadline() {
    assert_eq!(APPROVAL_DEADLINE, Duration::from_secs(25 * 60));
    let config = SupervisorConfig {
        approval_deadline: Duration::from_secs(2),
        ..limits()
    };
    let world = World::with(1, config, |_| {}).await;
    let began = chrono::Utc::now();
    let started = world.start("edit").await;
    let asked = world.asked(&started).await;
    let expires_at = asked.detail.as_ref().unwrap().expires_at.clone();
    let expires_at = chrono::DateTime::parse_from_rfc3339(&expires_at).unwrap();
    assert!(expires_at > began + chrono::TimeDelta::seconds(1));

    let ended = world.settled(&started).await;

    assert!(chrono::Utc::now() >= expires_at);
    assert_eq!(ending(&ended), REFUSED);
    let expired = [WithdrawnReason::Expired];
    assert_eq!(world.withdrawn(&started).await, expired);
    let late = world.reply(&asked, Decision::Once).await;
    assert_eq!(late, Err(SessionError::Conflict));
    assert_eq!(world.file(), ORIGINAL);
    world.assert_nothing_left().await;
}

#[tokio::test]
async fn a_duplicate_request_id_is_denied() {
    let world = World::new().await;
    let started = world.start("repeated_id").await;
    let asked = world.asked(&started).await;
    world.reply(&asked, Decision::Once).await.unwrap();
    assert_eq!(ending(&world.settled(&started).await), REFUSED);
    assert_eq!(world.shown(&started).await.len(), 1);
    let refusals = world.refusals(&started).await;
    assert_eq!(refusals, ["This request was already made."]);
    assert_eq!(world.file(), REVIEWED);
}

#[tokio::test]
async fn a_stale_revision_is_refused() {
    let world = World::new().await;
    let started = world.start("edit").await;
    let asked = world.asked(&started).await;
    let mut stale = asked.clone();
    stale.revision += 1;
    let refused = world.reply(&stale, Decision::Once).await;
    assert_eq!(refused, Err(SessionError::Conflict));
    // It still waits, and can be answered.
    assert_eq!(world.asked(&started).await, asked);
    assert_eq!(world.file(), ORIGINAL);
    world.reply(&asked, Decision::Once).await.unwrap();
    assert_eq!(ending(&world.settled(&started).await), SUCCEEDED);
}

#[tokio::test]
async fn an_answer_for_another_session_is_refused() {
    let world = World::new().await;
    let first = world.start("edit").await;
    let old = world.asked(&first).await;
    world.stop(&first).await;
    let second = world.start("edit").await;
    let current = world.asked(&second).await;
    for (approval, session) in [(&old, &second), (&current, &first), (&old, &first)] {
        let mut wrong = approval.clone();
        wrong.session_id = session.id;
        let refused = world.reply(&wrong, Decision::Once).await;
        assert_eq!(refused, Err(SessionError::Conflict));
    }
    assert_eq!(world.asked(&second).await, current);
    assert_eq!(world.file(), ORIGINAL);
    world.stop(&second).await;
    world.assert_nothing_left().await;
}

#[tokio::test]
async fn two_projects_cannot_answer_each_others_requests() {
    let world = World::with(2, limits(), |_| {}).await;
    let first = world.try_start(0, "edit").await.unwrap();
    let second = world.try_start(1, "edit").await.unwrap();
    let asked = [world.asked(&first).await, world.asked(&second).await];
    // With the project alone, and with the project and its session.
    for (approval, other) in [(&asked[0], &second), (&asked[1], &first)] {
        let mut wrong = approval.clone();
        wrong.project_id = other.project_id;
        assert!(world.reply(&wrong, Decision::Once).await.is_err());
        wrong.session_id = other.id;
        assert!(world.reply(&wrong, Decision::Once).await.is_err());
    }
    assert_eq!([world.file_of(0), world.file_of(1)], [ORIGINAL, ORIGINAL]);

    world.reply(&asked[1], Decision::Once).await.unwrap();
    assert_eq!(ending(&world.settled(&second).await), SUCCEEDED);
    assert_eq!([world.file_of(0), world.file_of(1)], [ORIGINAL, REVIEWED]);
    assert_eq!(world.asked(&first).await, asked[0]);
    world.stop(&first).await;
    world.assert_nothing_left().await;
}

// Requests that are never shown

#[tokio::test]
async fn a_request_before_a_valid_start_is_denied_without_being_shown() {
    let world = World::new().await;
    let ended = world.run("asks_before_init").await;
    // The start that followed was valid, and the run reported success.
    assert_eq!(ending(&ended), REFUSED);
    assert!(ended.conversation_started);
    assert!(world.shown(&ended).await.is_empty());

    const EARLY: &str = "Devpulse could not check how this run started.";
    assert_eq!(world.refusals(&ended).await, [EARLY]);

    let ended = world.run("asks_after_bad_init").await;
    assert_eq!(ending(&ended), UNKNOWN);
    assert!(world.shown(&ended).await.is_empty());
    assert_eq!(world.file(), ORIGINAL);
}

/// The output and the requests are read separately, so either can come first.
#[tokio::test]
async fn a_request_that_overtakes_a_valid_start_is_shown_once_it_is_accepted() {
    let world = World::new().await;
    let started = world.start("request_overtakes_init").await;
    let asked = world.asked(&started).await;
    assert!(world.session(&started).await.conversation_started);
    assert_eq!(asked.detail.as_ref().unwrap().after, "reviewed");
    assert_eq!(world.file(), ORIGINAL);
    world.reply(&asked, Decision::Once).await.unwrap();
    assert_eq!(ending(&world.settled(&started).await), SUCCEEDED);
    assert_eq!(world.file(), REVIEWED);
}

// Lost connections

#[tokio::test]
async fn losing_the_helper_ends_the_run_as_unknown() {
    // The second one never ends by itself. The first reports success, as the real CLI does.
    for prompt in ["helper_dies asked", "helper_dies asked_and_hangs"] {
        let world = World::new().await;
        let started = world.start(prompt).await;
        let asked = world.asked(&started).await;
        world.go();
        let ended = world.settled(&started).await;
        assert_eq!(ending(&ended), UNKNOWN, "{prompt}");
        assert_eq!(world.errors(&ended).await, [HELPER_LOST], "{prompt}");
        let lost = [WithdrawnReason::ConnectionLost];
        assert_eq!(world.withdrawn(&ended).await, lost);
        assert!(world.reply(&asked, Decision::Once).await.is_err());
        assert_eq!(world.file(), ORIGINAL);
        world.assert_nothing_left().await;
    }
}

/// Devpulse sees nothing of this, because every request has its own connection.
#[tokio::test]
async fn a_helper_that_dies_between_requests_never_ends_as_success() {
    let world = World::new().await;
    let ended = world.run("helper_dies between").await;
    assert_eq!(ending(&ended), UNKNOWN);
    assert_eq!(world.errors(&ended).await, [HELPER_LOST]);
    assert_eq!(world.output(&ended).await, ["done"]);
    assert_eq!(world.file(), ORIGINAL);

    // After a change that was allowed and made.
    let started = world.start("helper_dies closed").await;
    let asked = world.asked(&started).await;
    world.reply(&asked, Decision::Once).await.unwrap();
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), UNKNOWN);
    assert_eq!(world.errors(&ended).await, [HELPER_LOST]);
    assert_eq!(world.output(&ended).await, ["done"]);
    assert_eq!(world.file(), REVIEWED);

    // The CLI starts a helper that died again. If that works, nothing was lost.
    fs::write(world.projects[0].folder.join("example.txt"), ORIGINAL).unwrap();
    let started = world.start("helper_dies restarted").await;
    let asked = world.asked(&started).await;
    world.reply(&asked, Decision::Once).await.unwrap();
    assert_eq!(ending(&world.settled(&started).await), SUCCEEDED);
    assert_eq!(world.file(), REVIEWED);
    world.assert_nothing_left().await;
}

/// The answer was sent, but the helper is lost before it says that it read it.
#[tokio::test]
async fn only_a_failure_after_a_denial_stands_without_a_confirmation() {
    const BUDGET: &str = "Reached maximum budget ($5)";
    const UNCONFIRMED: &str =
        "Devpulse could not confirm an approval with this run, so its outcome is unknown.";
    let failed = (SessionState::Idle, RunOutcome::Failed);
    for (prompt, decision, end, errors) in [
        ("fails", Decision::Reject, failed, vec![BUDGET]),
        ("succeeds", Decision::Reject, UNKNOWN, vec![HELPER_LOST]),
        ("fails", Decision::Once, UNKNOWN, vec![BUDGET, UNCONFIRMED]),
        ("succeeds", Decision::Once, UNKNOWN, vec![UNCONFIRMED]),
    ] {
        let world = World::new().await;
        let started = world.start(&format!("answer_unconfirmed {prompt}")).await;
        let asked = world.asked(&started).await;
        let what = format!("{prompt} {decision:?}");
        assert!(world.reply(&asked, decision).await.is_err(), "{what}");
        // Until the run itself has ended, the session is unknown.
        let ended = eventually("the end of the run", || async {
            let session = world.session(&started).await;
            (session.state != SessionState::Unknown).then_some(session)
        })
        .await;
        assert_eq!(ending(&ended), end, "{what}");
        assert_eq!(world.errors(&ended).await, errors, "{what}");
        assert_eq!(world.file(), ORIGINAL);
        world.assert_nothing_left().await;
    }
}

#[tokio::test]
async fn losing_the_pipe_ends_the_run() {
    let world = World::new().await;
    // The CLI itself would go on forever.
    let ended = world.run("pipe_breaks").await;
    assert_eq!(ending(&ended), UNKNOWN);
    assert_eq!(world.errors(&ended).await, [HELPER_LOST]);
    assert_eq!(world.file(), ORIGINAL);
}

// Consent, stopping and closing

#[derive(Debug, Clone, Copy)]
enum Revoked {
    Consent,
    /// Given again, which is a new consent.
    Renewed,
    Trust,
    Folder,
}

const REVOKED: [Revoked; 4] = [
    Revoked::Consent,
    Revoked::Renewed,
    Revoked::Trust,
    Revoked::Folder,
];

async fn revoke(world: &World, what: Revoked) {
    let project = &world.projects[0];
    let root = project.folder.canonicalize().unwrap();
    match what {
        Revoked::Consent => {
            let (provider, root) = (SessionProviderKind::Claude, String::new());
            let revoked = world.repo.set_grant(project.id, provider, false, root, 0);
            assert_eq!(revoked.await.unwrap(), None);
        }
        Revoked::Renewed => {
            allow(&world.repo, project.id, &root).await.unwrap();
        }
        Revoked::Trust => {
            world.repo.set_trust(project.id, false).await.unwrap();
        }
        Revoked::Folder => {
            let other = root.with_extension("other");
            fs::create_dir(&other).unwrap();
            let moved = world.repo.relocate_project(project.id, &other);
            moved.await.unwrap();
        }
    }
}

#[tokio::test]
async fn revoking_consent_or_trust_or_moving_the_folder_denies_and_stops() {
    for what in REVOKED {
        let world = World::new().await;
        let started = world.start("edit").await;
        let asked = world.asked(&started).await;
        revoke(&world, what).await;
        assert!(world.repo.list_approvals().await.unwrap().is_empty());
        assert!(world.reply(&asked, Decision::Once).await.is_err());
        // As the app does after each of them.
        let stopped = session_runtime::stop_active(&world.service, started.project_id);
        stopped.await.unwrap();
        world.assert_nothing_left().await;
        assert_eq!(world.file(), ORIGINAL, "{what:?}");
        assert!(world.decisions(&started).await.is_empty());
    }
}

/// Consent can be lost after the service has checked it, before the decision is passed on.
#[tokio::test]
async fn consent_is_checked_again_before_a_change_is_allowed() {
    for what in REVOKED {
        let world = World::new().await;
        let started = world.start("edit").await;
        let asked = world.asked(&started).await;
        revoke(&world, what).await;

        let events = world.deliver(&started, reply(&asked, Decision::Once)).await;

        let withdrawn = SessionEventPayload::ApprovalWithdrawn {
            approval_id: asked.id,
            reason: WithdrawnReason::ConnectionLost,
        };
        assert_eq!(events[0].payload, withdrawn, "{what:?}");
        // Nobody else stops it.
        let ended = world.settled(&started).await;
        assert_eq!(ending(&ended), UNKNOWN);
        assert_eq!(world.file(), ORIGINAL);
        world.assert_nothing_left().await;
    }
}

#[derive(Debug, Clone, Copy)]
enum Failure {
    Projects,
    Consent,
    /// No answer in time.
    Stalled,
}

/// What is stored, which cannot be read once.
struct Unreadable {
    stored: Arc<dyn StoredProjects>,
    failure: Arc<Mutex<Option<Failure>>>,
}

#[async_trait::async_trait]
impl StoredProjects for Unreadable {
    async fn projects(&self) -> Result<Vec<devpulse_core::Project>, Refusal> {
        let is_now = |failure: &mut Failure| matches!(failure, Failure::Projects);
        if self.failure.lock().unwrap().take_if(is_now).is_some() {
            return Err(Refusal::new("the projects could not be read"));
        }
        self.stored.projects().await
    }

    async fn consent(&self, project_id: Uuid) -> Result<Option<SessionGrant>, Refusal> {
        let failure = self.failure.lock().unwrap().take();
        match failure {
            Some(Failure::Stalled) => std::future::pending().await,
            Some(_) => Err(Refusal::new("the consent could not be read")),
            None => self.stored.consent(project_id).await,
        }
    }
}

/// A check that fails says nothing about the consent. It denies one request, and no more.
#[tokio::test]
async fn consent_that_cannot_be_checked_denies_only_that_request() {
    for what in [Failure::Projects, Failure::Consent, Failure::Stalled] {
        let failure = Arc::new(Mutex::new(None));
        let fails = failure.clone();
        let world = World::with(1, limits(), |config| {
            let stored = config.stored.clone();
            config.stored = Arc::new(Unreadable {
                stored,
                failure: fails,
            });
        })
        .await;
        let started = world.start("two_edits").await;
        let first = world.asked(&started).await;
        *failure.lock().unwrap() = Some(what);

        let answered = world.reply(&first, Decision::Once).await.unwrap();

        assert_eq!(answered.state, SessionState::Running, "{what:?}");
        assert!(failure.lock().unwrap().is_none(), "{what:?} was not met");
        let unchecked = [WithdrawnReason::CheckFailed];
        assert_eq!(world.withdrawn(&started).await, unchecked, "{what:?}");
        assert_eq!(world.file(), ORIGINAL);

        // The run goes on, and its next request is checked anew.
        let next = world.asked(&started).await;
        assert_ne!(next.id, first.id);
        world.reply(&next, Decision::Once).await.unwrap();
        assert_eq!(ending(&world.settled(&started).await), REFUSED);
        assert_eq!(world.file(), PUBLISHED);
        assert_eq!(world.withdrawn(&started).await, unchecked);
        assert_eq!(world.decisions(&started).await, [Decision::Once]);
        world.assert_nothing_left().await;
    }
}

async fn asks_with_a_child(world: &World) -> CodingSession {
    let started = world.start("child_process asks").await;
    world.asked(&started).await;
    // The CLI, its helper and its child.
    assert!(world.service.provider.processes().unwrap() >= 3);
    started
}

#[tokio::test]
async fn stop_while_waiting_leaves_no_process() {
    let world = World::new().await;
    let started = asks_with_a_child(&world).await;
    let stopped = world.stop(&started).await;
    let cancelled = (SessionState::Interrupted, RunOutcome::Cancelled);
    assert_eq!(ending(&stopped), cancelled);
    world.assert_nothing_left().await;
    assert!(world.repo.list_approvals().await.unwrap().is_empty());
    assert_eq!(world.file(), ORIGINAL);
    assert_eq!(ending(&world.session(&started).await), cancelled);
}

/// Not a test of its own: the process that the next test kills.
#[tokio::test]
#[ignore = "started by killing_the_host_leaves_no_process"]
async fn host() {
    let world = World::new().await;
    asks_with_a_child(&world).await;
    println!("\nFOLDER {}", world.projects[0].folder.display());
    std::future::pending::<()>().await;
}

#[tokio::test]
async fn killing_the_host_leaves_no_process() {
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
    let folder = timeout(LONG, async {
        loop {
            let line = lines.next_line().await.unwrap().expect("host ended early");
            if let Some(folder) = line.strip_prefix("FOLDER ") {
                return PathBuf::from(folder);
            }
        }
    });
    let folder = folder.await.unwrap();
    // Windows refuses to rename a folder while any process works in it.
    let probe = folder.with_extension("probe");
    assert!(fs::rename(&folder, &probe).is_err());
    host.kill().await.unwrap();
    eventually("every process to end", || async {
        fs::rename(&folder, &probe).ok()
    })
    .await;
    let left = fs::read_to_string(probe.join("example.txt")).unwrap();
    assert_eq!(left, ORIGINAL);
}
