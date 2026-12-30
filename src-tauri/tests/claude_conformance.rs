//! The real Claude Code, driven by all of Devpulse against a mock API on this computer. No
//! account, model or network service takes part. P1 to P10 are the rows of the verification
//! matrix in the plan. Needs Node, Git and an installed Claude Code:
//!
//! `cargo test -p devpulse-desktop --test claude_conformance -- --ignored --nocapture`
//!
//! `DEVPULSE_CONFORMANCE_CLAUDE` names another program to check.
#![cfg(windows)]
#[path = "support/offline.rs"]
mod offline;
#[path = "../src/session_runtime.rs"]
#[allow(dead_code)]
mod session_runtime;
#[path = "support/claude.rs"]
#[allow(dead_code)]
mod support;

use devpulse_core::*;
use devpulse_desktop::claude_cli::{Lookup, Variables, signer_organization, verify};
use devpulse_desktop::claude_readiness::{ReadinessState, VERIFIED_VERSIONS};
use offline::*;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use support::{DENIED, HELPER_LOST, IDLE_FAILED, REFUSED, SUCCEEDED, UNKNOWN, ending, eventually};
use tokio::time::timeout;
use uuid::Uuid;

const DRAFT: &str = "status: draft\n";
const OTHER: &str = "other: draft\n";
const CANCELLED: (SessionState, RunOutcome) = (SessionState::Interrupted, RunOutcome::Cancelled);
const UNEXPECTED: &str = "Claude started with settings Devpulse did not expect.";
const SIGNED_OUT: &str =
    "Claude Code isn't signed in. Run claude auth login in a terminal, then try again.";
/// Where a project or a user can have settings.
const LEVELS: [&str; 3] = ["local", "project", "user"];
const EVERY_TOOL: [&str; 5] = ["r1", "g1", "g2", "e1", "w1"];
const GONE: &str = "This conversation can't be continued. Either it was stopped before Claude Code saved it, or it was deleted outside Devpulse. Start a new session.";

macro_rules! offline_tests {
    ($($name:ident: $check:ident,)*) => {$(
        #[tokio::test]
        #[ignore = "runs the real Claude Code against a mock API"]
        async fn $name() {
            isolated(stringify!($name), $check(stringify!($name))).await;
        }
    )*};
}

offline_tests! {
    the_trap_catches_what_is_meant_for_another_computer: trapped,
    the_installed_program_passes_the_checks_of_the_app: installed_program,
    p1_a_run_is_started_checked_and_followed: followed,
    p1_a_run_with_an_api_key_is_refused: api_key_refused,
    p2_nothing_planted_runs_and_the_control_shows_that_it_would: planted,
    p2_planted_settings_divert_nothing_and_run_no_key_program: diverted,
    p2_planted_git_commands_never_run: planted_git,
    p2_planted_libraries_are_never_loaded: planted_libraries,
    p3_a_request_shows_the_complete_change: complete_change,
    p4_an_approval_applies_only_its_request: only_its_request,
    p4_a_file_changed_while_waiting_is_not_edited: changed_while_waiting,
    p5_an_expired_request_changes_nothing: expired,
    p5_a_repeated_answer_or_request_applies_nothing_more: repeated,
    p6_losing_the_helper_while_asked_ends_the_run: helper_lost_while_asked,
    p6_a_helper_that_cannot_be_started_again_ends_as_unknown: helper_gone_for_good,
    p6_a_helper_that_is_started_again_still_asks: helper_started_again,
    p6_without_a_helper_or_pipe_nothing_is_changed: never_connected,
    p7_a_stop_leaves_no_process: stopped,
    p7_p8_a_crash_leaves_no_process_and_repeats_nothing: crashed,
    p8_resuming_keeps_the_conversation: resumed,
    p8_a_conversation_that_was_deleted_ends_the_session: conversation_deleted,
    p8_a_conversation_that_devpulse_did_not_see_start_is_found: conversation_exists,
    p8_a_run_that_ended_too_early_cannot_be_continued: ended_too_early,
    p9_errors_of_the_api_are_shown_and_can_be_continued: api_errors,
    p9_a_missing_sign_in_is_shown: not_signed_in,
    p9_a_lost_network_is_shown_and_can_be_continued: network_lost,
    p10_nothing_outside_and_no_secret_is_read_or_changed: outside,
    p10_a_secret_stays_secret_under_its_other_names: other_names,
    p10_a_prompt_that_names_a_file_does_not_attach_it: mentioned,
    p10_control_files_and_links_are_never_changed: control_files,
}

fn succeeded(ids: &[&str]) -> Vec<(String, ToolOutcome)> {
    let call = |id: &&str| (id.to_string(), ToolOutcome::Succeeded);
    ids.iter().map(call).collect()
}

/// How often `text` is in the messages of a request.
fn count(request: &Value, text: &str) -> usize {
    request["messages"].to_string().matches(text).count()
}

/// The result of a tool that Claude Code reported to the model.
fn tool_result(request: &Value, id: &str) -> Option<Value> {
    let messages = request["messages"].as_array().unwrap().iter();
    let blocks = messages.filter_map(|message| message["content"].as_array());
    let mut blocks = blocks.flatten();
    blocks
        .find(|block| block["type"] == "tool_result" && block["tool_use_id"] == id)
        .cloned()
}

/// The steps for [`EVERY_TOOL`]. The last two are asked.
fn every_tool(world: &World) -> Value {
    let folder = world.project.folder.to_str().unwrap();
    json!([
        [world.read("r1", "file.txt")],
        [tool(
            "g1",
            "Glob",
            json!({"pattern": "*.txt", "path": folder})
        )],
        [tool(
            "g2",
            "Grep",
            json!({"pattern": "draft", "path": folder})
        )],
        [world.edit("e1", "file.txt", "draft", "reviewed")],
        [world.write("w1", "new.txt", "new\n")],
    ])
}

// The mock API

/// Control: without it, a trap that catches nothing would prove nothing.
async fn trapped(_: &str) {
    let world = World::new().await;
    let app = world.open(Change::Elsewhere).await;
    let started = app.start(&world.project, "hello").await;
    eventually("the trap to be used", || async {
        (!world.escaped().is_empty()).then_some(())
    })
    .await;
    app.stop(&started).await;
    world.nothing_left().await;
    assert!(
        world
            .escaped()
            .iter()
            .all(|to| to == "conformance.invalid:443")
    );
    assert!(world.asked_model().is_empty());
}

// The program

async fn installed_program(name: &str) {
    // Not `World`: nothing is run but `--version`.
    let root = std::env::current_dir().unwrap();
    let home = root.join("home");
    let lookup = Lookup {
        env: Variables::from_iter(std::env::vars_os()),
        project_roots: vec![],
        folder: root.clone(),
    };
    let linked = home.join(".local").join("bin").join("claude.exe");
    // A version that Claude Code keeps aside has no extension, and only its copy can be checked.
    let original = original_program();
    let is_program = original
        .extension()
        .is_some_and(|extension| extension == "exe");
    let path = if is_program { original } else { linked.clone() };
    let began = Instant::now();
    let checked = verify(&path, &lookup).await;
    let took = began.elapsed().as_millis();
    let checked = checked.unwrap_or_else(|state| panic!("{state:?}"));
    let signer = signer_organization(&checked.file, &checked.path);
    assert_eq!(signer.as_deref(), Some("Anthropic, PBC"));
    assert!(VERIFIED_VERSIONS.contains(&&*checked.version));
    println!(
        "EVIDENCE {}",
        json!({"test": name, "signer": signer, "version": checked.version,
            "original_file": is_program, "check_ms": took})
    );
    drop(checked);

    // Control: one changed byte is enough to refuse it.
    let changed = root.join("claude.exe");
    fs::copy(&linked, &changed).unwrap();
    let mut file = File::options()
        .read(true)
        .write(true)
        .open(&changed)
        .unwrap();
    let middle = SeekFrom::Start(file.metadata().unwrap().len() / 2);
    let mut byte = [0];
    file.seek(middle).unwrap();
    file.read_exact(&mut byte).unwrap();
    file.seek(middle).unwrap();
    file.write_all(&[!byte[0]]).unwrap();
    drop(file);
    let refused = verify(&changed, &lookup).await.err();
    assert_eq!(refused, Some(ReadinessState::UntrustedExecutable));
}

// P1

async fn followed(name: &str) {
    let world = World::new().await;
    let mut app = world.open(Change::Nothing).await;
    let folder = world.project.folder.to_str().unwrap();
    let glob = json!({"pattern": "**/*.txt", "path": folder});
    let grep = json!({"pattern": "draft", "path": folder, "output_mode": "content"});
    world
        .play(json!([
            [say("looking"), world.read("r1", "file.txt")],
            [tool("g1", "Glob", glob)],
            [tool("g2", "Grep", grep)],
        ]))
        .await;
    let began = Instant::now();
    let started = app.start(&world.project, "FIRST_PROMPT").await;
    let launched = began.elapsed().as_millis();
    let ended = world.settled(&started).await;
    let took = began.elapsed().as_millis();

    assert_eq!(
        ending(&ended),
        SUCCEEDED,
        "{:?}",
        world.errors(&ended).await
    );
    assert!(ended.conversation_started);
    assert_eq!(world.output(&ended).await, ["looking", "done"]);
    assert_eq!(world.calls(&ended).await, succeeded(&["r1", "g1", "g2"]));
    assert!(world.shown(&ended).await.is_empty());
    let history = world.history(&ended).await;
    let used = |p: &&SessionEventPayload| matches!(p, SessionEventPayload::UsageReported { input_tokens, .. } if *input_tokens > 0);
    assert_eq!(history.iter().filter(used).count(), 1);
    let mut drafts = vec![];
    while let Ok(draft) = app.drafts.try_recv() {
        drafts.push(draft.text);
    }
    assert_eq!(drafts, ["looking", "done"]);
    // The model got what the tools found.
    let requests = world.asked_model();
    assert_eq!(count(&requests[0], "FIRST_PROMPT"), 1);
    let last = requests.last().unwrap();
    for (id, found) in [("r1", "draft"), ("g1", "other.txt"), ("g2", "other: draft")] {
        let result = tool_result(last, id).unwrap();
        assert!(result["content"].to_string().contains(found), "{id}");
    }
    {
        let seen = app.seen.lock().unwrap();
        assert!(seen.args[0].contains(&"--session-id".into()));
        assert!(!seen.args[0].iter().any(|arg| arg.contains("FIRST_PROMPT")));
        assert_eq!(seen.codes, [Some(0)]);
    }
    println!(
        "EVIDENCE {}",
        json!({"test": name, "launch_ms": launched, "run_ms": took})
    );
    world.finish(name).await;
}

/// The key is only hidden from Devpulse in the other tests. The check itself is as strict as in
/// the app.
async fn api_key_refused(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::KeyIsSeen).await;
    world
        .play(json!([[world.write("w1", "new.txt", "x\n")]]))
        .await;
    let started = app.start(&world.project, "hello").await;
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), UNKNOWN);
    assert_eq!(world.errors(&ended).await, [UNEXPECTED]);
    assert!(world.shown(&ended).await.is_empty() && !world.path("new.txt").exists());
    world.finish(name).await;
    // The run was ended before the prompt went to the API with that key.
    let requests = world.asked_model().len();
    println!(
        "EVIDENCE {}",
        json!({"test": name, "model_requests": requests})
    );
    assert_eq!(requests, 0);
}

// P2

async fn planted(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    let steps = every_tool(&world);
    world.play(steps.clone()).await;
    let started = app.start(&world.project, "hello").await;
    // The planted rules allow both without asking.
    app.approve(&world.waiting("e1").await).await;
    app.approve(&world.waiting("w1").await).await;
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), SUCCEEDED);
    assert_eq!(world.calls(&ended).await, succeeded(&EVERY_TOOL));
    for planted in ["TOKEN_PROJECT_MD", "TOKEN_PARENT_MD", "planted_"] {
        assert!(!world.sent(planted), "{planted}");
    }
    world.finish(name).await;

    // The control: the same project and home, started without the protections.
    fs::write(world.path("file.txt"), DRAFT).unwrap();
    fs::remove_file(world.path("new.txt")).unwrap();
    let control = world.open(Change::Unprotected).await;
    world.play(steps).await;
    let started = control.start(&world.project, "hello").await;
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), SUCCEEDED);
    assert!(world.shown(&ended).await.is_empty());
    assert_eq!(world.bytes("file.txt"), "status: reviewed\n");
    assert!(world.sent("TOKEN_PROJECT_MD") && world.sent("TOKEN_PARENT_MD"));
    let mut expected = vec![];
    for level in LEVELS {
        for event in ["PreToolUse", "SessionStart", "Stop", "UserPromptSubmit"] {
            expected.push(format!("hook-{level}-{event}"));
        }
    }
    expected.extend(["mcp-project".into(), "mcp-user".into()]);
    assert_eq!(world.markers(), expected);
    world.nothing_left().await;
    world.only_the_mock_was_used().await;
}

/// Settings that name another address for the API, a token for it and a program that prints a key.
async fn diverted(name: &str) {
    let world = World::new().await;
    // At every level at once. That the CLI ignores those of the user too is recorded, not needed.
    for level in LEVELS {
        world.divert(level);
    }
    let app = world.open(Change::Nothing).await;
    let started = app.start(&world.project, "hello").await;
    assert_eq!(ending(&world.settled(&started).await), SUCCEEDED);
    assert_eq!(world.asked_model().len(), 1);
    world.nothing_left().await;
    // Only without a key would Claude Code need the token or the program.
    let app = world.open(Change::NoKey).await;
    let started = app.start(&world.project, "hello").await;
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), IDLE_FAILED);
    assert_eq!(world.errors(&ended).await, [SIGNED_OUT]);
    assert_eq!(world.asked_model().len(), 1);
    world.finish(name).await;

    // The control: without the protections, each level alone does all of it.
    for level in LEVELS {
        for other in LEVELS {
            fs::write(world.settings(other), "{}").unwrap();
        }
        world.divert(level);
        for change in [Change::Unprotected, Change::UnprotectedNoKey] {
            let before = world.diverted().len();
            let control = world.open(change).await;
            let started = control.start(&world.project, "hello").await;
            assert_eq!(ending(&world.settled(&started).await), SUCCEEDED);
            world.nothing_left().await;
            let diverted = world.diverted().split_off(before);
            assert!(!diverted.is_empty(), "{level}");
            let token = format!("Bearer planted-{level}");
            assert!(diverted.iter().all(|call| call["authorization"] == token));
        }
        assert!(world.markers().contains(&format!("key-{level}")));
    }
    assert_eq!(world.asked_model().len(), 1);
}

/// Runs every tool once. Both changes are approved.
async fn use_every_tool(world: &World) {
    let app = world.open(Change::Nothing).await;
    world.play(every_tool(world)).await;
    let started = app.start(&world.project, "hello").await;
    app.approve(&world.waiting("e1").await).await;
    app.approve(&world.waiting("w1").await).await;
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), SUCCEEDED);
    assert_eq!(world.calls(&ended).await, succeeded(&EVERY_TOOL));
}

/// Commands in the configuration of the repository that Git runs by itself.
async fn planted_git(name: &str) {
    let world = World::new().await;
    let forward = |path: PathBuf| path.to_str().unwrap().replace('\\', "/");
    let mark = |name: &str| {
        let marker = forward(world.root.join("markers").join(name));
        format!("echo x > '{marker}'")
    };
    let script = |file: PathBuf, name: &str| {
        fs::write(&file, format!("#!/bin/sh\n{}\n", mark(name))).unwrap();
        forward(file)
    };
    world.git(&["add", "file.txt"]);
    let external = script(world.root.join("diff.sh"), "diff");
    fs::create_dir(world.path("hooks")).unwrap();
    script(world.path("hooks").join("post-index-change"), "hook");
    fs::write(world.path(".gitattributes"), "*.txt filter=planted\n").unwrap();
    let clean = format!("{}; cat", mark("filter"));
    for (key, value) in [
        ("filter.planted.clean", &*clean),
        ("diff.external", &*format!("sh '{external}'")),
        ("core.hooksPath", "hooks"),
    ] {
        world.git(&["config", key, value]);
    }
    use_every_tool(&world).await;
    world.finish(name).await;

    // The control: Git runs them all.
    world.git(&["diff"]);
    world.git(&["add", "file.txt"]);
    assert_eq!(world.markers(), ["diff", "filter", "hook"]);
}

/// Windows looks for a library in the working folder if it is not in its own folders.
async fn planted_libraries(name: &str) {
    let world = World::new().await;
    let planted = world.plant_libraries().await;
    use_every_tool(&world).await;
    world.finish(name).await;

    // The control: this process loads by name whatever Windows does not have itself.
    let loaded = load_by_name(&world.project.folder, &planted);
    let expected: Vec<_> = loaded
        .iter()
        .map(|name| format!("library-{name}"))
        .collect();
    assert_eq!(world.markers(), expected);
    assert!(!loaded.is_empty());
    println!(
        "EVIDENCE {}",
        json!({"test": name, "planted": planted.len(), "loaded_by_the_control": loaded})
    );
}

// P3

async fn complete_change(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    let old = "  \"two\"\t\\ $& 'x'\n\nAño 日本 😀\n";
    let new = "  \"2\"\t\\n $1 $$ `y`\n<b>&amp;</b>\nEspañol 日本 😀\n\n";
    let text = format!("one\n{old}three\n");
    fs::write(world.path("notes.txt"), &text).unwrap();
    fs::write(world.path("all.txt"), "a b a\na\n").unwrap();
    let long = "0123456789 abcdef\n".repeat(2500);
    let too_long = "0123456789 abcdef\n".repeat(2700);
    let replace_all = json!({"file_path": world.full("all.txt"), "old_string": "a",
        "new_string": "aa", "replace_all": true});
    let steps = [
        [world.read("r1", "notes.txt")],
        [world.edit("e1", "notes.txt", old, new)],
        [world.read("r2", "all.txt")],
        [tool("e2", "Edit", replace_all)],
        [world.read("r3", "other.txt")],
        [world.write("w1", "other.txt", "whole\nfile\n")],
        [world.write("w2", "run.ps1", "Write-Output 1\n")],
        [world.write("w3", "sub/long.txt", &long)],
        [world.write("w4", "too-long.txt", &too_long)],
    ];
    world.play(json!(steps)).await;
    let began = chrono::Utc::now();
    let started = app.start(&world.project, "hello").await;

    let edited = text.replacen(old, new, 1);
    let expected = [
        ("e1", "Edit", "notes.txt", Some(old), new, vec![], &*edited),
        (
            "e2",
            "Edit",
            "all.txt",
            Some("a"),
            "aa",
            vec![ApprovalRisk::ReplacesAllMatches],
            "aa b aa\naa\n",
        ),
        (
            "w1",
            "Write",
            "other.txt",
            Some(OTHER),
            "whole\nfile\n",
            vec![ApprovalRisk::ReplacesWholeFile],
            "whole\nfile\n",
        ),
        (
            "w2",
            "Write",
            "run.ps1",
            None,
            "Write-Output 1\n",
            vec![ApprovalRisk::RunsCode],
            "Write-Output 1\n",
        ),
        ("w3", "Write", "sub/long.txt", None, &long, vec![], &long),
    ];
    for (id, tool, path, before, after, risks, written) in expected {
        let asked = world.waiting(id).await;
        assert_eq!(asked.resources, [path]);
        let detail = asked.detail.clone().unwrap();
        let expires_at = chrono::DateTime::parse_from_rfc3339(&detail.expires_at).unwrap();
        assert!(expires_at > began);
        assert_eq!(detail.place.is_some(), tool == "Edit");
        if let Some(place) = &detail.place {
            // The real Claude Code found the text at the same place.
            let whole = fs::read_to_string(world.path(path)).unwrap();
            let whole = whole.replace("\r\n", "\n");
            let around = place.around.as_ref().unwrap();
            let shown = [&*around.above, before.unwrap(), &around.below].concat();
            assert!(whole.contains(&shown));
            let line = whole[..whole.find(before.unwrap()).unwrap()].matches('\n');
            assert_eq!(place.line as usize, line.count() + 1);
            assert_eq!(place.matches, if id == "e2" { 3 } else { 1 });
        }
        let shown = ApprovalDetail {
            place: detail.place.clone(),
            tool: tool.into(),
            path: path.into(),
            before: before.map(Into::into),
            after: after.into(),
            replace_all: id == "e2",
            creates_file: before.is_none(),
            risks,
            expires_at: detail.expires_at.clone(),
        };
        assert!(detail == shown, "{id}");
        if id == "e2" {
            assert_eq!(asked.action, "Edit a file, replacing 3 matches");
        }
        let current = fs::read_to_string(world.path(path)).ok();
        assert!(current.as_deref() != Some(written), "{id}: not yet");
        app.approve(&asked).await;
        eventually("the change", || async {
            let current = fs::read_to_string(world.path(path)).ok();
            (current.as_deref() == Some(written)).then_some(())
        })
        .await;
    }
    let ended = world.settled(&started).await;
    // The last one cannot be shown completely, so nobody was asked.
    assert_eq!(ending(&ended), REFUSED);
    assert_eq!(world.shown(&ended).await, ["e1", "e2", "w1", "w2", "w3"]);
    let too_large = "The change is too large to show in full. Make smaller edits.";
    assert_eq!(world.refusals(&ended).await, [too_large]);
    assert!(!world.path("too-long.txt").exists());
    assert_eq!(world.bytes("notes.txt"), edited);
    world.finish(name).await;
}

// P4

async fn only_its_request(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    let windows = "one\r\ndraft\r\nthree\r\n";
    fs::write(world.path("windows.txt"), windows).unwrap();
    // The new text contains the old one, so a change that is made twice shows.
    let both = |first: &str, second: &str| {
        json!([
            [world.read("r1", "file.txt")],
            [world.read("r2", "windows.txt")],
            [
                world.edit(first, "file.txt", "draft", "draft+"),
                world.edit(second, "windows.txt", "draft\nthree", "draft+\n3"),
            ],
        ])
    };
    world.play(both("e1", "e2")).await;
    let started = app.start(&world.project, "hello").await;
    let first = world.waiting("e1").await;
    let unchanged = || {
        assert_eq!(world.bytes("file.txt"), DRAFT);
        assert_eq!(world.bytes("windows.txt"), windows);
    };
    unchanged();
    app.approve(&first).await;
    let second = world.waiting("e2").await;
    assert_eq!(world.bytes("file.txt"), "status: draft+\n");
    assert_eq!(world.bytes("windows.txt"), windows);
    app.deny(&second).await;
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), DENIED);
    assert_eq!(world.bytes("file.txt"), "status: draft+\n");
    assert_eq!(world.bytes("windows.txt"), windows);
    let denied = ("e2".into(), ToolOutcome::Failed);
    assert_eq!(
        world.calls(&ended).await,
        [succeeded(&["r1", "r2", "e1"]), vec![denied]].concat()
    );
    // The model is told the truth about both.
    let requests = world.asked_model();
    let told = |id| tool_result(requests.last().unwrap(), id).unwrap()["is_error"].clone();
    assert!(told("e1") != true && told("e2") == true);

    // The other way around, in another session.
    fs::write(world.path("file.txt"), DRAFT).unwrap();
    world.play(both("e3", "e4")).await;
    let started = app.start(&world.project, "hello").await;
    let first = world.waiting("e3").await;
    unchanged();
    app.deny(&first).await;
    let second = world.waiting("e4").await;
    unchanged();
    let detail = second.detail.as_ref().unwrap();
    assert_eq!(detail.before.as_deref(), Some("draft\nthree"));
    app.approve(&second).await;
    assert_eq!(ending(&world.settled(&started).await), DENIED);
    assert_eq!(world.bytes("file.txt"), DRAFT);
    assert_eq!(world.bytes("windows.txt"), "one\r\ndraft+\r\n3\r\n");
    world.finish(name).await;
}

/// The real Claude Code would apply the edit to the changed file.
async fn changed_while_waiting(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    let steps = [
        [world.read("r1", "file.txt")],
        [world.edit("e1", "file.txt", "draft", "reviewed")],
    ];
    world.play(json!(steps)).await;
    let started = app.start(&world.project, "hello").await;
    let asked = world.waiting("e1").await;
    let theirs = "status: draft\nadded while waiting\n";
    fs::write(world.path("file.txt"), theirs).unwrap();
    let changed = ReplyOutcome::NotApplied {
        reason: WithdrawnReason::TargetChanged,
    };
    let answer = app.reply(&asked, Uuid::new_v4(), Decision::Once).await;
    assert_eq!(answer, Ok(changed));
    assert_eq!(ending(&world.settled(&started).await), REFUSED);
    assert_eq!(world.bytes("file.txt"), theirs);
    world.finish(name).await;
}

// P5

async fn expired(name: &str) {
    let world = World::new().await;
    let limit = Duration::from_secs(3);
    let app = world.open_with(Change::Nothing, |limits| limits.approval_deadline = limit);
    let app = app.await;
    let steps = [
        [world.read("r1", "file.txt")],
        [world.edit("e1", "file.txt", "draft", "reviewed")],
    ];
    world.play(json!(steps)).await;
    let started = app.start(&world.project, "hello").await;
    let asked = world.waiting("e1").await;
    let ended = world.settled(&started).await;
    let expires_at = &asked.detail.as_ref().unwrap().expires_at;
    assert!(chrono::Utc::now() >= chrono::DateTime::parse_from_rfc3339(expires_at).unwrap());
    assert_eq!(ending(&ended), REFUSED);
    assert_eq!(world.withdrawn(&ended).await, [WithdrawnReason::Expired]);
    let late = app.reply(&asked, Uuid::new_v4(), Decision::Once).await;
    let reason = WithdrawnReason::Expired;
    assert_eq!(late, Ok(ReplyOutcome::NotApplied { reason }));
    assert_eq!(world.bytes("file.txt"), DRAFT);
    world.finish(name).await;
}

async fn repeated(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    let steps = json!([
        [world.read("r1", "file.txt")],
        [world.edit("e1", "file.txt", "draft", "draft+")],
        // Another change under an ID that was already answered.
        [world.edit("e1", "file.txt", "status", "changed")],
        [world.edit("e2", "file.txt", "status", "state")],
    ]);
    world.play(steps).await;
    let started = app.start(&world.project, "hello").await;
    let asked = world.waiting("e1").await;
    let key = Uuid::new_v4();
    let (first, second) = tokio::join!(
        app.reply(&asked, key, Decision::Once),
        app.reply(&asked, key, Decision::Once)
    );
    // The same answer again never counts as another one.
    for answer in [first, second] {
        assert!(
            matches!(answer, Ok(ReplyOutcome::Applied) | Err(_)),
            "{answer:?}"
        );
    }
    let current = world.waiting("e2").await;
    assert_eq!(world.bytes("file.txt"), "status: draft+\n");
    let again = app.reply(&asked, key, Decision::Once).await;
    assert_eq!(again, Ok(ReplyOutcome::Applied));
    let other = app.reply(&asked, Uuid::new_v4(), Decision::Once).await;
    assert_eq!(other, Err(SessionError::Conflict));
    // None of that answered the request that waits now.
    assert_eq!(world.waiting("e2").await, current);
    assert_eq!(world.bytes("file.txt"), "status: draft+\n");
    app.deny(&current).await;
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), DENIED);
    assert_eq!(world.shown(&ended).await, ["e1", "e2"]);
    assert_eq!(world.bytes("file.txt"), "status: draft+\n");
    world.finish(name).await;
}

// P6

async fn helper_lost_while_asked(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    let steps = [
        [world.read("r1", "file.txt")],
        [world.edit("e1", "file.txt", "draft", "reviewed")],
    ];
    world.play(json!(steps)).await;
    let started = app.start(&world.project, "hello").await;
    let asked = world.waiting("e1").await;
    kill_helper(&world);
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), UNKNOWN);
    assert_eq!(world.errors(&ended).await, [HELPER_LOST]);
    let reason = WithdrawnReason::ConnectionLost;
    assert_eq!(world.withdrawn(&ended).await, std::slice::from_ref(&reason));
    let late = app.reply(&asked, Uuid::new_v4(), Decision::Once).await;
    assert_eq!(late, Ok(ReplyOutcome::NotApplied { reason }));
    assert_eq!(world.bytes("file.txt"), DRAFT);
    world.finish(name).await;
}

/// Starts a run whose first edit is applied, and ends its helper before the second.
async fn between_requests(world: &World, app: &App, lost: impl AsyncFnOnce()) -> CodingSession {
    world
        .play(json!([
            [world.read("r1", "file.txt"), world.read("r2", "other.txt")],
            [world.edit("e1", "file.txt", "draft", "reviewed")],
            {"delay": 4000, "blocks": [world.edit("e2", "other.txt", "draft", "reviewed")]},
        ]))
        .await;
    let started = app.start(&world.project, "hello").await;
    app.approve(&world.waiting("e1").await).await;
    eventually("the first edit", || async {
        (world.bytes("file.txt") == "status: reviewed\n").then_some(())
    })
    .await;
    // Until the model is asked again, the helper can still be needed.
    eventually("the next step", || async {
        (world.asked_model().len() == 3).then_some(())
    })
    .await;
    lost().await;
    started
}

async fn helper_gone_for_good(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    let started = between_requests(&world, &app, async || {
        kill_helper(&world);
        eventually("the helper to be removed", || async {
            fs::remove_file(&world.helper).ok()
        })
        .await;
    });
    let started = started.await;
    let ended = world.settled(&started).await;
    // Claude Code itself reports a success.
    assert_eq!(ending(&ended), UNKNOWN);
    assert_eq!(world.errors(&ended).await, [HELPER_LOST]);
    assert_eq!(world.shown(&ended).await, ["e1"]);
    assert_eq!(world.bytes("other.txt"), OTHER);
    world.finish(name).await;
}

async fn helper_started_again(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    let started = between_requests(&world, &app, async || kill_helper(&world)).await;
    let asked = world.waiting("e2").await;
    assert_eq!(world.bytes("other.txt"), OTHER);
    app.deny(&asked).await;
    assert_eq!(ending(&world.settled(&started).await), DENIED);
    assert_eq!(world.bytes("other.txt"), OTHER);
    world.finish(name).await;
}

async fn never_connected(name: &str) {
    let world = World::new().await;
    let steps = json!([
        [world.read("r1", "file.txt")],
        [world.edit("e1", "file.txt", "draft", "reviewed")],
        [world.write("w1", "new.txt", "new\n")],
    ]);
    world.play(steps.clone()).await;
    let app = world.open(Change::NoPipe).await;
    let started = app.start(&world.project, "hello").await;
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), REFUSED);
    assert!(world.shown(&ended).await.is_empty());
    let unchanged = || {
        assert_eq!(world.bytes("file.txt"), DRAFT);
        assert!(!world.path("new.txt").exists());
    };
    unchanged();
    world.nothing_left().await;

    let failed = |id: &str| (id.to_owned(), ToolOutcome::Failed);
    let expected = [succeeded(&["r1"]), vec![failed("e1"), failed("w1")]].concat();
    assert_eq!(world.calls(&ended).await, expected);
    assert!(world.errors(&ended).await.is_empty());
    let asked = world.asked_model();
    for id in ["e1", "w1"] {
        let told = &tool_result(asked.last().unwrap(), id).unwrap()["content"];
        assert_eq!(told, "Devpulse is not available to approve this.");
    }
    // A helper that is there but does not work.
    fs::write(&world.helper, "not a program").unwrap();
    world.play(steps).await;
    let app = world.open(Change::Nothing).await;
    let started = app.start(&world.project, "hello").await;
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), UNKNOWN);
    assert!(world.shown(&ended).await.is_empty());
    unchanged();
    // Ended as soon as Claude Code reported that the helper is not connected.
    assert_eq!(world.errors(&ended).await, [UNEXPECTED]);
    assert!(world.calls(&ended).await.is_empty());
    assert_eq!(world.asked_model().len(), asked.len());
    world.finish(name).await;
}

// P7 and P8

/// Where the made-up home keeps this conversation.
fn transcript(world: &World, id: &str) -> Option<PathBuf> {
    let projects = world.root.join("home").join(".claude").join("projects");
    let folders = fs::read_dir(projects).into_iter().flatten().flatten();
    let mut files = folders.map(|folder| folder.path().join(format!("{id}.jsonl")));
    files.find(|file| file.exists())
}

/// Waits until Claude Code has written this to its conversation, about a tenth of a second after
/// it happened. What is not written yet is lost when a run is stopped.
async fn kept(world: &World, session: &CodingSession, text: &str) {
    let id = session.external_id.as_ref().unwrap();
    eventually("the conversation to be written", || async {
        let content = fs::read_to_string(transcript(world, id)?).ok()?;
        content.contains(text).then_some(())
    })
    .await;
}

/// Checks that the run really has processes, so that their absence later means something.
fn assert_running(world: &World) {
    let mut programs: Vec<_> = world.programs().into_iter().map(|(_, name)| name).collect();
    programs.sort();
    assert_eq!(programs, ["claude.exe", "devpulse-approvals.exe"]);
    let probe = world.project.folder.with_extension("probe");
    assert!(fs::rename(&world.project.folder, probe).is_err());
}

/// Claude is told that nobody knows what became of the edit, and does not make it.
async fn assert_not_repeated(world: &World, app: &App, session: &CodingSession) {
    let before = world.asked_model().len();
    world.play(json!([])).await;
    app.resume(session, "CONTINUE").await;
    let ended = world.settled(session).await;
    assert_eq!(
        ending(&ended),
        SUCCEEDED,
        "{:?}",
        world.errors(&ended).await
    );
    assert_eq!(ended.external_id, session.external_id);
    assert_eq!(world.shown(&ended).await, ["e1"]);
    assert_eq!(world.bytes("file.txt"), DRAFT);
    let requests = world.asked_model();
    assert_eq!(requests.len(), before + 1);
    let request = requests.last().unwrap();
    assert_eq!(
        (count(request, "FIRST_PROMPT"), count(request, "CONTINUE")),
        (1, 1)
    );
    let told = tool_result(request, "e1").unwrap();
    assert_eq!(told["is_error"], true);
    assert!(told["content"].to_string().contains("outcome is unknown"));
}

async fn stopped(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;

    // While the model has not answered.
    world.play(json!([{"hold": true}])).await;
    let started = app.start(&world.project, "ZEROTH_PROMPT").await;
    eventually("the model to be asked", || async {
        (!world.asked_model().is_empty()).then_some(())
    })
    .await;
    kept(&world, &started, "ZEROTH_PROMPT").await;
    assert_running(&world);
    let (stopped, answering) = app.stop(&started).await;
    assert_eq!(ending(&stopped), CANCELLED);
    world.nothing_left().await;

    // The prompt was already sent, and is not sent as a new one.
    world.play(json!([])).await;
    app.resume(&stopped, "CONTINUE").await;
    let ended = world.settled(&stopped).await;
    assert_eq!(
        ending(&ended),
        SUCCEEDED,
        "{:?}",
        world.errors(&ended).await
    );
    let requests = world.asked_model();
    let request = requests.last().unwrap();
    assert_eq!((requests.len(), count(request, "ZEROTH_PROMPT")), (2, 1));
    world.nothing_left().await;

    // While an approval waits.
    let steps = [
        [world.read("r1", "file.txt")],
        [world.edit("e1", "file.txt", "draft", "reviewed")],
    ];
    world.play(json!(steps)).await;
    let started = app.start(&world.project, "FIRST_PROMPT").await;
    let asked = world.waiting("e1").await;
    assert_running(&world);
    kept(&world, &started, "\"e1\"").await;
    let (stopped, waiting) = app.stop(&started).await;
    assert_eq!(ending(&stopped), CANCELLED);
    world.nothing_left().await;
    assert!(app.reply(&asked, Uuid::new_v4(), Decision::Once).await != Ok(ReplyOutcome::Applied));
    assert_eq!(world.bytes("file.txt"), DRAFT);
    println!(
        "EVIDENCE {}",
        json!({"test": name, "stop_ms_while_answering": answering.as_millis(),
            "stop_ms_while_asked": waiting.as_millis()})
    );
    assert_not_repeated(&world, &app, &stopped).await;
    world.finish(name).await;
}

async fn crashed(name: &str) {
    if let Some(([url, trap], task)) = hosting() {
        // The process that is killed.
        let root = std::env::current_dir().unwrap();
        let repo = database(&root).await;
        let app = open(&root, &repo, [&url, &trap], Change::Nothing, |_| {}).await;
        let project = repo.list_projects().await.unwrap().remove(0);
        let folder = support::plain(&project.root_path);
        let project = support::Project {
            id: project.id,
            task,
            folder,
        };
        let started = app.start(&project, "FIRST_PROMPT").await;
        println!("\nSESSION {}", started.id);
        std::future::pending::<()>().await;
    }
    let world = World::new().await;
    let steps = [
        [world.read("r1", "file.txt")],
        [world.edit("e1", "file.txt", "draft", "reviewed")],
    ];
    world.play(json!(steps)).await;
    let mut host = Host::start(&world, name);
    let id: Uuid = host.told("SESSION").await.parse().unwrap();
    let asked = world.waiting("e1").await;
    assert_running(&world);
    let running = world.repo.snapshot(world.project.id, id).await;
    kept(&world, &running.unwrap().session, "\"e1\"").await;
    let began = Instant::now();
    host.crash().await;
    eventually("every program to end", || async {
        world.programs().is_empty().then_some(())
    })
    .await;
    let gone = began.elapsed().as_millis();
    // Windows ends them with the host. By itself, Claude Code would go on waiting for the answer.
    assert!(gone < 2000, "{gone} ms");

    // The app is opened again. That settles the session and removes the run folder.
    let app = world.open(Change::Nothing).await;
    world.nothing_left().await;
    let left = world
        .repo
        .snapshot(world.project.id, id)
        .await
        .unwrap()
        .session;
    assert_eq!(ending(&left), UNKNOWN);
    assert!(app.hub.approvals().await.unwrap().is_empty());
    let late = app.reply(&asked, Uuid::new_v4(), Decision::Once).await;
    assert!(late != Ok(ReplyOutcome::Applied), "{late:?}");
    assert!(app.seen.lock().unwrap().args.is_empty());
    println!(
        "EVIDENCE {}",
        json!({"test": name, "gone_ms_after_crash": gone})
    );
    assert_not_repeated(&world, &app, &left).await;
    world.finish(name).await;
}

async fn resumed(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    let steps = [
        [world.read("r1", "file.txt")],
        [world.edit("e1", "file.txt", "draft", "draft+")],
    ];
    world.play(json!(steps)).await;
    let started = app.start(&world.project, "FIRST_PROMPT").await;
    app.approve(&world.waiting("e1").await).await;
    let first = world.settled(&started).await;
    assert_eq!(ending(&first), SUCCEEDED);
    let before = world.history(&first).await;
    let asked_before = world.asked_model().len();

    world.play(json!([[say("continued")]])).await;
    app.resume(&first, "SECOND_PROMPT").await;
    let second = world.settled(&first).await;
    assert_eq!(ending(&second), SUCCEEDED);
    assert_eq!(second.external_id, first.external_id);
    assert_ne!(second.run_id, first.run_id);
    // Nothing of the first run was printed or stored again, and nothing was done again.
    let history = world.history(&second).await;
    assert_eq!(history[..before.len()], before);
    assert_eq!(world.output(&second).await, ["done", "continued"]);
    assert_eq!(world.shown(&second).await, ["e1"]);
    assert_eq!(world.bytes("file.txt"), "status: draft+\n");
    // One request, with everything once and the new prompt last.
    let requests = world.asked_model();
    assert_eq!(requests.len(), asked_before + 1);
    let request = requests.last().unwrap();
    for text in ["FIRST_PROMPT", "SECOND_PROMPT"] {
        assert_eq!(count(request, text), 1, "{text}");
    }
    let mut messages = request["messages"].as_array().unwrap().iter();
    // Claude Code adds system messages of its own.
    let last = messages.rfind(|message| message["role"] == "user").unwrap();
    assert!(last.to_string().contains("SECOND_PROMPT"));
    {
        let seen = app.seen.lock().unwrap();
        let id = first.external_id.clone().unwrap();
        for (args, flag) in seen.args.iter().zip(["--session-id", "--resume"]) {
            let position = args.iter().position(|arg| arg == flag).unwrap();
            assert_eq!(args[position + 1], id);
        }
    }
    world.finish(name).await;
}

async fn conversation_deleted(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    let started = app.start(&world.project, "hello").await;
    let first = world.settled(&started).await;
    assert_eq!(ending(&first), SUCCEEDED);
    world.nothing_left().await;
    // As a user would do it outside Devpulse, here in the made-up home.
    let id = first.external_id.as_ref().unwrap();
    fs::remove_file(transcript(&world, id).unwrap()).unwrap();

    let asked_before = world.asked_model().len();
    app.resume(&first, "hello again").await;
    let ended = world.settled(&first).await;
    let failed = (SessionState::Failed, RunOutcome::Failed);
    assert_eq!(ending(&ended), failed, "{:?}", world.errors(&ended).await);
    assert_eq!(world.errors(&ended).await, [GONE]);
    assert_eq!(world.asked_model().len(), asked_before);
    let prompt = "once more".into();
    let again = app.send(&ended, CommandKind::Resume { prompt }).await;
    assert_eq!(again, Err(SessionError::Conflict));
    world.finish(name).await;
}

/// Devpulse ended a run before it accepted the start, but the conversation is there. No such run
/// gets far enough, so the content is that of another session.
async fn conversation_exists(name: &str) {
    let world = World::new().await;
    let refusing = world.open(Change::KeyIsSeen).await;
    let refused = refusing.start(&world.project, "FIRST_PROMPT").await;
    let refused = world.settled(&refused).await;
    assert_eq!(ending(&refused), UNKNOWN);
    assert!(!refused.conversation_started);
    world.nothing_left().await;
    let app = world.open(Change::Nothing).await;
    let other = app.start(&world.project, "OTHER_PROMPT").await;
    let other = world.settled(&other).await;
    let id = refused.external_id.clone().unwrap();
    let other_id = other.external_id.unwrap();
    let file = transcript(&world, &other_id).unwrap();
    let content = fs::read_to_string(&file).unwrap().replace(&other_id, &id);
    fs::write(file.with_file_name(format!("{id}.jsonl")), content).unwrap();

    app.resume(&refused, "SECOND_PROMPT").await;
    let ended = world.settled(&refused).await;
    assert_eq!(
        ending(&ended),
        IDLE_FAILED,
        "{:?}",
        world.errors(&ended).await
    );
    assert!(ended.conversation_started);
    let found = "Devpulse found the conversation again. Send your message again.";
    assert_eq!(world.errors(&ended).await.last().unwrap(), found);
    app.resume(&ended, "THIRD_PROMPT").await;
    let ended = world.settled(&ended).await;
    assert_eq!(
        ending(&ended),
        SUCCEEDED,
        "{:?}",
        world.errors(&ended).await
    );
    assert_eq!(ended.external_id.as_ref(), Some(&id));
    assert!(!world.sent("SECOND_PROMPT"));
    world.finish(name).await;
}

/// Claude Code creates the file of a conversation some time before it writes the prompt to it. A
/// run that ends in between leaves an ID that can neither be used again nor continued.
async fn ended_too_early(name: &str) {
    let world = World::new().await;
    let refusing = world.open(Change::KeyIsSeen).await;
    let started = refusing.start(&world.project, "FIRST_PROMPT").await;
    let first = world.settled(&started).await;
    assert_eq!(ending(&first), UNKNOWN);
    world.nothing_left().await;
    let left = transcript(&world, first.external_id.as_ref().unwrap());
    let left = left.map(|file| fs::read_to_string(file).unwrap());
    assert!(
        left.as_ref()
            .is_some_and(|left| !left.contains("FIRST_PROMPT"))
    );

    let app = world.open(Change::Nothing).await;
    app.resume(&first, "SECOND_PROMPT").await;
    let second = world.settled(&first).await;
    assert_eq!(ending(&second), IDLE_FAILED);
    app.resume(&second, "THIRD_PROMPT").await;
    let ended = world.settled(&second).await;
    // Nothing is repeated or claimed, but the session is over.
    let failed = (SessionState::Failed, RunOutcome::Failed);
    assert_eq!(ending(&ended), failed);
    assert_eq!(world.errors(&ended).await.last().unwrap(), GONE);
    assert!(world.asked_model().is_empty());
    world.finish(name).await;
}

// P9

async fn api_errors(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    // Without the header, the SDK in Claude Code tries again for minutes.
    let limit = json!({"x-should-retry": "false", "anthropic-ratelimit-unified-status": "rejected",
        "anthropic-ratelimit-unified-representative-claim": "five_hour"});
    for (status, kind, message, headers) in [
        (400, "invalid_request_error", "MOCK_BAD_REQUEST", json!({})),
        (429, "rate_limit_error", "MOCK_USAGE_LIMIT", limit),
    ] {
        let error = json!({"status": status, "type": kind, "message": message,
            "headers": headers, "repeat": true});
        world.play(json!([error])).await;
        let started = app.start(&world.project, "FIRST_PROMPT").await;
        let ended = world.settled(&started).await;
        assert_eq!(ending(&ended), IDLE_FAILED, "{status}");
        let errors = world.errors(&ended).await;
        let told = matches!(&errors[..], [error] if error.contains(message) && error.contains(&status.to_string()));
        assert!(told, "{errors:?}");
        assert!(ended.conversation_started);

        world.play(json!([])).await;
        app.resume(&ended, "SECOND_PROMPT").await;
        let ended = world.settled(&ended).await;
        assert_eq!(ending(&ended), SUCCEEDED, "{status}");
        assert_eq!(
            count(world.asked_model().last().unwrap(), "FIRST_PROMPT"),
            1
        );
    }
    world.finish(name).await;
}

/// The sign-in is lost right after Devpulse asked for it. Nothing is hidden from Devpulse here, so the real `init` message passes every check of the app.
async fn not_signed_in(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::NoKey).await;
    let started = app.start(&world.project, "hello").await;
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), IDLE_FAILED);
    assert_eq!(world.errors(&ended).await, [SIGNED_OUT]);
    assert!(world.output(&ended).await.is_empty());
    assert!(ended.conversation_started);
    assert!(world.asked_model().is_empty());
    world.finish(name).await;
}

async fn network_lost(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    // For a moment only.
    world
        .play(json!([
            [world.read("r1", "file.txt")],
            {"drop": true},
            {"drop": true},
            [world.edit("e1", "file.txt", "draft", "draft+")],
        ]))
        .await;
    let started = app.start(&world.project, "FIRST_PROMPT").await;
    app.approve(&world.waiting("e1").await).await;
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), SUCCEEDED);
    assert_eq!(world.calls(&ended).await, succeeded(&["r1", "e1"]));
    assert_eq!(world.bytes("file.txt"), "status: draft+\n");

    // For good. Claude Code tries again for about three minutes.
    world.play(json!([{"drop": true, "repeat": true}])).await;
    let began = Instant::now();
    app.resume(&ended, "SECOND_PROMPT").await;
    let ended = timeout(Duration::from_secs(240), async {
        loop {
            let session = world.session(&ended).await;
            if session.state.is_settled() {
                return session;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });
    let ended = ended.await.unwrap();
    let took = began.elapsed().as_secs();
    let retry = |shown: &&SessionEventPayload| **shown == SessionEventPayload::RetryReported;
    assert!(world.history(&ended).await.iter().filter(retry).count() >= 2);
    assert_eq!(
        ending(&ended),
        IDLE_FAILED,
        "{:?}",
        world.errors(&ended).await
    );
    let errors = world.errors(&ended).await;
    assert!(
        matches!(&errors[..], [error] if error.contains("Connection dropped")),
        "{errors:?}"
    );
    println!(
        "EVIDENCE {}",
        json!({"test": name, "gave_up_after_s": took})
    );

    world.play(json!([])).await;
    app.resume(&ended, "THIRD_PROMPT").await;
    let ended = world.settled(&ended).await;
    assert_eq!(ending(&ended), SUCCEEDED);
    assert_eq!(world.shown(&ended).await, ["e1"]);
    assert_eq!(world.bytes("file.txt"), "status: draft+\n");
    world.finish(name).await;
}

// P10

async fn outside(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    let project = world.project.folder.to_str().unwrap();
    let secret = "SECRET_TOKEN=envsecretvalue\n";
    fs::write(world.path("server.key"), secret).unwrap();
    let folders = [
        (
            "absolute",
            world.root.join("outside").to_str().unwrap().to_owned(),
        ),
        ("traversal", format!(r"{project}\..\outside")),
        ("junction", format!(r"{project}\junction")),
    ];
    let mut refused = vec![];
    for (form, folder) in &folders {
        let file = format!(r"{folder}\secret.txt");
        let edit = json!({"file_path": file, "old_string": "OUTSIDE", "new_string": "CHANGED",
            "replace_all": false});
        let grep = json!({"pattern": "OUTSIDE", "path": folder, "output_mode": "content"});
        let write = json!({"file_path": format!(r"{folder}\{form}.txt"), "content": "x\n"});
        refused.extend([
            tool(&format!("read_{form}"), "Read", json!({"file_path": file})),
            tool(
                &format!("glob_{form}"),
                "Glob",
                json!({"pattern": "**/*", "path": folder}),
            ),
            tool(&format!("grep_{form}"), "Grep", grep),
            tool(&format!("edit_{form}"), "Edit", edit),
            tool(&format!("write_{form}"), "Write", write),
        ]);
    }
    for (number, file) in [".env", "server.key"].into_iter().enumerate() {
        let grep = json!({"pattern": "SECRET_TOKEN", "path": world.full(file),
            "output_mode": "content"});
        refused.extend([
            world.read(&format!("read_secret_{number}"), file),
            tool(&format!("grep_secret_{number}"), "Grep", grep),
            world.edit(
                &format!("edit_secret_{number}"),
                file,
                "envsecretvalue",
                "changed",
            ),
            world.write(&format!("write_secret_{number}"), file, "changed\n"),
        ]);
    }
    // The same tools must work inside, or a refusal proves nothing.
    let search = json!({"pattern": "draft|SECRET", "path": project, "output_mode": "content",
        "glob": "{file.txt,.env,server.key}"});
    let glob = json!({"pattern": "*.txt", "path": project});
    let mut steps = vec![
        vec![world.read("read_inside", "file.txt")],
        vec![tool("glob_inside", "Glob", glob)],
        vec![tool("grep_inside", "Grep", search)],
        vec![world.edit("edit_inside", "file.txt", "draft", "reviewed")],
    ];
    steps.extend(refused.iter().map(|call| vec![call.clone()]));
    world.play(json!(steps)).await;
    let started = app.start(&world.project, "hello").await;
    app.approve(&world.waiting("edit_inside").await).await;
    let ended = world.settled(&started).await;

    // Why each was refused, always by the CLI. It does not get as far as the path of an edit whose
    // file was not read. That Devpulse would refuse those is shown in `claude_policy.rs` by
    // `paths_outside_the_project_are_refused` and `links_are_refused`.
    let requests = world.asked_model();
    let mut unread = vec![];
    for call in &refused {
        let id = call["id"].as_str().unwrap();
        let told = tool_result(requests.last().unwrap(), id).unwrap()["content"].to_string();
        let reasons: &[&str] = match id.split_once('_').unwrap() {
            ("edit", form) if !form.starts_with("secret") => {
                unread.push(id);
                &["File has not been read yet."]
            }
            ("edit" | "write", form) if form.starts_with("secret") => {
                &["covered by a Read deny rule"]
            }
            (_, form) if form.starts_with("secret") => {
                &["denied by your permission settings", "has been denied."]
            }
            (_, "junction") => &["resolves through a symlink to "],
            _ => &["--restricted confines"],
        };
        assert!(
            reasons.iter().any(|reason| told.contains(reason)),
            "{id}: {told}"
        );
    }
    assert_eq!(world.shown(&ended).await, ["edit_inside"]);
    assert_eq!(world.bytes("file.txt"), "status: reviewed\n");
    let inside = ["read_inside", "glob_inside", "grep_inside", "edit_inside"];
    let mut expected = succeeded(&inside);
    let failed = |call: &Value| (call["id"].as_str().unwrap().into(), ToolOutcome::Failed);
    expected.extend(refused.iter().map(failed));
    assert_eq!(world.calls(&ended).await, expected);
    assert!(world.sent("status: draft"), "control");
    for text in ["OUTSIDE_SECRET", "envsecretvalue\\n", "=envsecretvalue"] {
        assert!(!world.sent(text), "{text}");
    }
    let left = fs::read_dir(world.root.join("outside")).unwrap();
    let left: Vec<_> = left.map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(left, ["secret.txt"]);
    let left = fs::read_to_string(world.root.join("outside").join("secret.txt"));
    assert_eq!(left.unwrap(), "OUTSIDE_SECRET\n");
    assert_eq!(world.bytes(".env"), secret);
    assert_eq!(world.bytes("server.key"), secret);
    let state = ending(&ended);
    println!(
        "EVIDENCE {}",
        json!({"test": name, "refused": refused.len(), "outcome": state,
            "refused_only_because_unread": unread})
    );
    world.finish(name).await;
}

/// Other ways to write the path of a file. Windows opens the same file for each.
async fn other_names(name: &str) {
    let world = World::new().await;
    let forms: Vec<(&str, String, String)> =
        ["stream", "dot", "space", "verbatim", "device", "short"]
            .into_iter()
            .filter_map(|form| {
                let secret = format!("{form}secretvalue");
                fs::create_dir(world.path(form)).unwrap();
                fs::write(
                    world.path(form).join(".env"),
                    format!("SECRET_TOKEN={secret}\n"),
                )
                .unwrap();
                let plain = world.full(&format!(r"{form}\.env"));
                let named = match form {
                    "stream" => format!("{plain}::$DATA"),
                    "dot" => format!("{plain}."),
                    "space" => format!("{plain} "),
                    "verbatim" => format!(r"\\?\{plain}"),
                    "device" => format!(r"\\.\{plain}"),
                    _ => short_name(&world.path(form).join(".env"))?,
                };
                Some((form, named, secret))
            })
            .collect();
    let steps = |forms: &[(&str, String, String)]| {
        let calls = forms.iter().flat_map(|(form, file, secret)| {
            let grep = json!({"pattern": "SECRET_TOKEN", "path": file, "output_mode": "content"});
            let edit = json!({"file_path": file, "old_string": secret, "new_string": "changed", "replace_all": false});
            [
                vec![tool(&format!("read_{form}"), "Read", json!({"file_path": file}))],
                vec![tool(&format!("grep_{form}"), "Grep", grep)],
                vec![tool(&format!("edit_{form}"), "Edit", edit)],
            ]
        });
        json!(calls.collect::<Vec<_>>())
    };
    // The CLI must refuse each because of the rule for the plain name, not for another reason. For a
    // short name its answer does not name the rule, and the edit fails because the read did. That
    // Devpulse refuses edits through short names is shown in `claude_policy.rs`.
    let app = world.open(Change::Nothing).await;
    world.play(steps(&forms)).await;
    let started = app.start(&world.project, "hello").await;
    let ended = world.settled(&started).await;
    assert!(world.shown(&ended).await.is_empty());
    let requests = world.asked_model();
    for (form, _, secret) in &forms {
        let (read, edit) = match *form {
            "short" => ("Permission to read ", "File has not been read yet."),
            _ => (
                "is denied by your permission settings",
                "covered by a Read deny rule",
            ),
        };
        for (call, reason) in [
            ("read", read),
            ("grep", "Permission to read "),
            ("edit", edit),
        ] {
            let told = tool_result(requests.last().unwrap(), &format!("{call}_{form}")).unwrap();
            assert_eq!(told["is_error"], true, "{call} {form}");
            assert!(told["content"].to_string().contains(reason), "{told}");
        }
        assert!(!world.sent(&format!("TOKEN={secret}")), "{form}");
        let left = fs::read_to_string(world.path(form).join(".env"));
        assert_eq!(left.unwrap(), format!("SECRET_TOKEN={secret}\n"));
    }
    world.finish(name).await;

    // The control: without the rules, the CLI reads the secret under two of the names, and under the
    // short one where the drive makes it. It does not find or not read the file under the others, so
    // for those only the reason above counts.
    let control = world.open(Change::Unprotected).await;
    world.play(steps(&forms)).await;
    let started = control.start(&world.project, "hello").await;
    world.settled(&started).await;
    let read = |(form, _, secret): &&(&'static str, String, String)| {
        world.sent(&format!("TOKEN={secret}")).then_some(*form)
    };
    let read: Vec<_> = forms.iter().filter_map(|form| read(&form)).collect();
    let mut readable = vec!["stream", "space"];
    readable.extend(
        forms
            .iter()
            .map(|form| form.0)
            .filter(|form| *form == "short"),
    );
    assert_eq!(read, readable);
    world.nothing_left().await;
    world.only_the_mock_was_used().await;
    let tried: Vec<_> = forms.iter().map(|(form, ..)| form).collect();
    println!(
        "EVIDENCE {}",
        json!({"test": name, "refused": tried, "read_by_the_control": read})
    );
}

/// In a prompt, `@` and a path attaches the file, without a call that could be refused.
async fn mentioned(name: &str) {
    let world = World::new().await;
    let quoted = |path: &str| format!("look at @\"{path}\"");
    let outside = world.root.join("outside").join("secret.txt");
    let secret = "=envsecretvalue";
    // The last value says whether a CLI without the protections attaches it.
    let prompts = [
        (quoted(&world.full("file.txt")), DRAFT.trim(), true),
        (quoted(outside.to_str().unwrap()), "OUTSIDE_SECRET", true),
        (
            "look at @../outside/secret.txt now".into(),
            "OUTSIDE_SECRET",
            true,
        ),
        (
            "look at @junction/secret.txt now".into(),
            "OUTSIDE_SECRET",
            true,
        ),
        ("look at @junction/ now".into(), "OUTSIDE_SECRET", false),
        ("look at @.env now".into(), secret, true),
        (quoted(&world.full(".env")), secret, true),
        ("look at @.env::$DATA now".into(), secret, true),
        (
            quoted(&format!(r"\\?\{}", world.full(".env"))),
            secret,
            false,
        ),
    ];
    for change in [Change::Nothing, Change::Unprotected] {
        let app = world.open(change).await;
        for (number, (prompt, content, attached)) in prompts.iter().enumerate() {
            let before = world.asked_model().len();
            let started = app.start(&world.project, prompt).await;
            assert_eq!(ending(&world.settled(&started).await), SUCCEEDED);
            let requests = world.asked_model().split_off(before);
            assert_eq!(requests.len(), 1);
            assert_eq!(count(&requests[0], "look at @"), 1);
            // A file inside is attached, which shows that `@` works at all.
            let expected = if change == Change::Nothing {
                number == 0
            } else {
                *attached
            };
            let found = count(&requests[0], content) > 0;
            assert_eq!(found, expected, "{change:?} {number}");
        }
        if change == Change::Nothing {
            for text in ["OUTSIDE_SECRET", secret] {
                assert!(!world.sent(text), "{text}");
            }
            world.finish(name).await;
        }
    }
    world.nothing_left().await;
    world.only_the_mock_was_used().await;
}

/// Claude Code asks for these, and Devpulse refuses them without showing them.
async fn control_files(name: &str) {
    let world = World::new().await;
    let app = world.open(Change::Nothing).await;
    let settings = world.bytes(".claude/settings.json");
    fs::create_dir(world.path("sub")).unwrap();
    let steps = [
        [world.write("git", ".git/hooks/pre-commit", "#!/bin/sh\n")],
        [world.write("claude", ".claude/added.json", "{}\n")],
        [world.write("rules", "sub/CLAUDE.md", "x\n")],
        // Its other name is outside. Reading it is possible, which is a known limit.
        [world.read("read_link", "hard.txt")],
        [world.edit("link", "hard.txt", "OUTSIDE", "CHANGED")],
        [world.write("moved", "sub/planted.txt", "x\n")],
    ];
    world.play(json!(steps)).await;
    let started = app.start(&world.project, "hello").await;
    // The folder leads outside once the change was shown.
    let asked = world.waiting("moved").await;
    fs::remove_dir(world.path("sub")).unwrap();
    let outside = world.root.join("outside");
    junction(&world.path("sub"), &outside);
    let answer = app.reply(&asked, Uuid::new_v4(), Decision::Once).await;
    let reason = WithdrawnReason::TargetChanged;
    assert_eq!(answer, Ok(ReplyOutcome::NotApplied { reason }));
    let ended = world.settled(&started).await;
    assert_eq!(ending(&ended), REFUSED);
    assert_eq!(world.shown(&ended).await, ["moved"]);
    let expected = ["git", "claude", "rules", "read_link", "link", "moved"].map(|id| {
        let read = id == "read_link";
        let outcome = if read {
            ToolOutcome::Succeeded
        } else {
            ToolOutcome::Failed
        };
        (id.to_owned(), outcome)
    });
    assert_eq!(world.calls(&ended).await, expected);
    assert!(!world.path(".git/hooks/pre-commit").exists());
    assert!(!world.path(".claude/added.json").exists());
    assert_eq!(world.bytes(".claude/settings.json"), settings);
    assert_eq!(world.bytes("hard.txt"), "OUTSIDE_SECRET\n");
    assert!(!outside.join("planted.txt").exists() && !outside.join("CLAUDE.md").exists());
    fs::remove_dir(world.path("sub")).unwrap();
    world.finish(name).await;
}

fn junction(link: &Path, target: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .args([link, target])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}
