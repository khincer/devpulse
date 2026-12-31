//! What each kind of provider message becomes. The messages are written by hand from the
//! documented format; none was recorded from a real Claude run.
#![cfg(windows)]
use SessionEventPayload::*;
use async_trait::async_trait;
use devpulse_core::*;
use devpulse_desktop::{
    approval_ipc::ApprovalRequest,
    approval_request::Shown,
    run_slots::RunSlots,
    run_stream::{
        DraftText, LINE_LIMIT, ReadEnd, activity, draft, failure_text, outcome, read_lines,
    },
    run_supervisor::{
        LaunchSpec, Overdue, Pace, Refusal, Reports, RunAdapter, RunDraft, RunFacts,
        SupervisedProvider, SupervisorConfig,
    },
    simulated_provider::{Launch, Scenario},
};
use serde_json::{Value, json};
use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    sync::mpsc,
    time::{Instant, advance, sleep, timeout},
};
use uuid::Uuid;

const LONG: Duration = Duration::from_secs(60);

fn assistant(content: Value) -> Value {
    json!({"type": "assistant", "message": {"content": content}})
}

fn assert_storable(payloads: &[SessionEventPayload]) {
    for payload in payloads {
        let event = ProviderEvent {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            payload: payload.clone(),
        };
        event.validate().unwrap();
    }
}

#[test]
fn text_and_tool_calls_keep_their_order() {
    let message = assistant(json!([
        {"type": "text", "text": "I will edit it."},
        {"type": "thinking", "thinking": "private"},
        {"type": "tool_use", "id": "call-1", "name": "Edit",
         "input": {"file_path": "src/a.rs", "old_string": "secret", "new_string": "b"}},
        {"type": "tool_use", "id": "call-2", "name": "Grep", "input": {"pattern": "todo"}},
        {"type": "tool_use", "id": "call-3", "name": "Other", "input": {"value": "hidden"}},
    ]));
    let started = |call_id: &str, tool: &str, target: &str| ToolStarted {
        call_id: call_id.into(),
        tool: tool.into(),
        target: target.into(),
    };
    assert_eq!(
        activity(&message),
        [
            OutputAdded {
                text: "I will edit it.".into()
            },
            started("call-1", "Edit", "src/a.rs"),
            started("call-2", "Grep", "todo"),
            started("call-3", "Other", ""),
        ]
    );
}

#[test]
fn tool_results_report_only_whether_they_worked() {
    let message = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "call-1", "content": "file contents"},
        {"type": "tool_result", "tool_use_id": "call-2", "is_error": true, "content": "no"},
    ]}});
    let finished = |call_id: &str, outcome| ToolFinished {
        call_id: call_id.into(),
        outcome,
    };
    assert_eq!(
        activity(&message),
        [
            finished("call-1", ToolOutcome::Succeeded),
            finished("call-2", ToolOutcome::Failed),
        ]
    );
}

#[test]
fn a_result_reports_usage_with_cached_input_and_any_error() {
    let usage = json!({"input_tokens": 10, "cache_creation_input_tokens": 20,
        "cache_read_input_tokens": 30, "output_tokens": 4});
    let done = json!({"type": "result", "subtype": "success", "is_error": false,
        "result": "Done", "usage": usage, "total_cost_usd": 0.0123456});
    let used = |cost_microusd| UsageReported {
        input_tokens: 60,
        output_tokens: 4,
        cost_microusd,
    };
    assert_eq!(activity(&done), [used(Some(12_346))]);

    // An API failure can be labelled a success.
    let failed = json!({"type": "result", "subtype": "success", "is_error": true,
        "result": "API Error", "usage": usage});
    let error = |message: &str| ErrorReported {
        message: message.into(),
    };
    assert_eq!(activity(&failed), [used(None), error("API Error")]);
    let stopped = json!({"type": "result", "subtype": "error_max_budget_usd"});
    assert_eq!(activity(&stopped), [error("error_max_budget_usd")]);
}

#[test]
fn oversized_values_are_split_or_shortened_to_fit() {
    let long = "é".repeat(17_000);
    let message = assistant(json!([
        {"type": "text", "text": long},
        {"type": "tool_use", "id": "call-1", "name": "n".repeat(300),
         "input": {"file_path": "é".repeat(2_000)}},
    ]));
    let shown = activity(&message);
    assert_storable(&shown);
    let text: String = shown
        .iter()
        .filter_map(|p| match p {
            OutputAdded { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, long, "no text may be lost");
    assert!(matches!(shown.last(), Some(ToolStarted { target, .. }) if target.ends_with('…')));

    let failed = json!({"type": "result", "subtype": "error", "is_error": true,
        "result": "é".repeat(3_000), "total_cost_usd": 1e30,
        "usage": {"input_tokens": u64::MAX, "cache_read_input_tokens": 5, "output_tokens": -1}});
    assert_storable(&activity(&failed));
}

#[test]
fn unknown_or_malformed_messages_show_nothing() {
    for message in [
        json!(null),
        json!([1]),
        json!({"type": "system", "subtype": "init"}),
        json!({"type": "new_kind", "message": {"content": [{"type": "text", "text": "x"}]}}),
        assistant(json!("text")),
        assistant(json!([{"type": "text", "text": ""}, {"type": "text"}, 5])),
        assistant(json!([{"type": "tool_use", "name": "Edit"}, {"type": "tool_use", "id": "a"}])),
        assistant(json!([{"type": "tool_use", "id": "i".repeat(201), "name": "Edit"}])),
        json!({"type": "result", "subtype": "success", "is_error": false}),
    ] {
        assert_eq!(activity(&message), [], "{message}");
    }
}

/// Starts what the test needs, and can claim an outcome whatever happened.
struct Script {
    folder: PathBuf,
    /// Runs the simulator instead of `run.cmd`.
    simulate: Option<Scenario>,
    /// Why every message is rejected.
    rejects: Option<String>,
    /// Denies every request without showing it.
    denies: bool,
    claims: Option<RunOutcome>,
    final_text: Option<String>,
}

#[async_trait]
impl RunAdapter for Script {
    fn kind(&self) -> SessionProviderKind {
        SessionProviderKind::Simulation
    }

    async fn launch(
        &self,
        session: &CodingSession,
        prompt: &str,
        pipe: &str,
    ) -> Result<LaunchSpec, Refusal> {
        let root = std::env::var_os("SystemRoot").unwrap();
        let mut spec = LaunchSpec {
            program: PathBuf::from(&root).join(r"System32\cmd.exe"),
            args: ["/d", "/c", "run.cmd"].map(Into::into).into(),
            env: vec![("SystemRoot".into(), root)],
            cwd: self.folder.clone(),
            stdin: vec![],
            held: vec![],
        };
        if let Some(scenario) = self.simulate {
            spec.program = env!("CARGO_BIN_EXE_devpulse-simulated-provider").into();
            spec.args.clear();
            spec.stdin = serde_json::to_vec(&Launch {
                helper: env!("CARGO_BIN_EXE_devpulse-approvals").into(),
                pipe: pipe.into(),
                run_id: session.run_id,
                scenario,
                prompt: prompt.into(),
            })
            .unwrap();
            spec.stdin.push(b'\n');
        }
        Ok(spec)
    }

    fn message(
        &self,
        _: &CodingSession,
        _: &mut RunFacts,
        message: &Value,
    ) -> Result<Vec<SessionEventPayload>, String> {
        if let Some(reason) = &self.rejects {
            return Err(reason.clone());
        }
        Ok(activity(message))
    }

    fn present(
        &self,
        _: &CodingSession,
        _: &ApprovalRequest,
        _: Duration,
    ) -> Result<Shown, &'static str> {
        if self.denies {
            return Err("Never allowed.");
        }
        Ok(Shown {
            action: "Edit".into(),
            resources: vec![],
            detail: None,
            target: None,
        })
    }

    fn still_valid(&self, _: &CodingSession, _: &Shown) -> bool {
        true
    }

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
        if let Some(outcome) = &self.claims {
            let text = Some("Finished successfully.".into());
            return (SessionState::Idle, outcome.clone(), text);
        }
        let outcome = outcome(code, facts);
        let state = match outcome {
            RunOutcome::Unknown => SessionState::Interrupted,
            RunOutcome::Failed => SessionState::Failed,
            _ => SessionState::Idle,
        };
        let text = self.final_text.clone();
        (state, outcome, text.or(failure_text(facts, code, stderr)))
    }
}

struct Started {
    provider: SupervisedProvider<Script>,
    reports: Reports,
    session: CodingSession,
    /// Removed once the run is over.
    _folder: tempfile::TempDir,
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

impl Started {
    async fn new(config: SupervisorConfig, prepare: impl FnOnce(&mut Script, &Path)) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let mut script = Script {
            folder: folder.path().into(),
            simulate: None,
            rejects: None,
            denies: false,
            claims: None,
            final_text: None,
        };
        prepare(&mut script, folder.path());
        let (provider, reports) = SupervisedProvider::with_adapter(script, config);
        let session = CodingSession {
            id: Uuid::new_v4(),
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
        };
        let start = CommandKind::Start {
            prompt: "Explain".into(),
        };
        provider
            .dispatch(operation(&session, start), session.clone())
            .await
            .unwrap();
        Self {
            provider,
            reports,
            session,
            _folder: folder,
        }
    }

    /// Everything stored until `last` is stored.
    async fn stored_until(
        &mut self,
        last: impl Fn(&SessionEventPayload) -> bool,
    ) -> Vec<SessionEventPayload> {
        let mut stored = vec![];
        while !stored.last().is_some_and(&last) {
            let report = timeout(LONG, self.reports.recv()).await.unwrap().unwrap();
            for event in report.events {
                event.validate().unwrap();
                stored.push(event.payload);
            }
            let _ = report.recorded.send(Ok(()));
        }
        stored
    }

    /// Everything stored before the end, and how the run ended.
    async fn finish(mut self) -> (Vec<SessionEventPayload>, SessionState, RunOutcome) {
        let ending = |payload: &SessionEventPayload| matches!(payload, StateChanged { state, .. } if *state != SessionState::Running);
        let mut stored = self.stored_until(ending).await;
        let Some(StateChanged { state, outcome }) = stored.pop() else {
            unreachable!()
        };
        assert_eq!(self.provider.processes().unwrap(), 0);
        (stored, state, outcome)
    }
}

/// Makes a process that prints exactly this and exits with `code`.
fn printing(folder: &Path, output: &[u8], errors: &str, code: i32) {
    std::fs::write(folder.join("out.txt"), output).unwrap();
    std::fs::write(folder.join("err.txt"), errors).unwrap();
    let script = format!("@type err.txt 1>&2\r\n@type out.txt\r\n@exit /b {code}\r\n");
    std::fs::write(folder.join("run.cmd"), script).unwrap();
}

async fn printed(
    output: &[u8],
    errors: &str,
    code: i32,
) -> (Vec<SessionEventPayload>, SessionState, RunOutcome) {
    let run = Started::new(limits(), |_, folder| {
        printing(folder, output, errors, code);
    });
    run.await.finish().await
}

fn lines(messages: &[Value]) -> Vec<u8> {
    let lines = messages.iter().map(|message| format!("{message}\n"));
    lines.collect::<String>().into_bytes()
}

fn init() -> Value {
    json!({"type": "system", "subtype": "init"})
}

fn text(uuid: &str, text: &str) -> Value {
    json!({"type": "assistant", "uuid": uuid,
        "message": {"content": [{"type": "text", "text": text}]}})
}

fn success() -> Value {
    json!({"type": "result", "subtype": "success", "is_error": false,
        "terminal_reason": "completed", "usage": {"input_tokens": 1, "output_tokens": 2}})
}

fn used() -> SessionEventPayload {
    UsageReported {
        input_tokens: 1,
        output_tokens: 2,
        cost_microusd: None,
    }
}

fn output(text: &str) -> SessionEventPayload {
    OutputAdded { text: text.into() }
}

fn error(message: &str) -> SessionEventPayload {
    ErrorReported {
        message: message.into(),
    }
}

const SUCCEEDED: (SessionState, RunOutcome) = (SessionState::Idle, RunOutcome::Succeeded);
const UNKNOWN: (SessionState, RunOutcome) = (SessionState::Interrupted, RunOutcome::Unknown);

#[tokio::test]
async fn a_run_longer_than_the_old_limit_still_succeeds() {
    let part = "x".repeat(1024);
    let mut messages = vec![init()];
    messages.extend((0..5 * 1024).map(|i| text(&format!("m{i}"), &part)));
    messages.push(success());

    let (stored, state, outcome) = printed(&lines(&messages), "", 0).await;

    assert_eq!((state, outcome), SUCCEEDED);
    let shown = stored.iter().filter(|p| **p == output(&part)).count();
    let kept = shown * serde_json::to_vec(&output(&part)).unwrap().len();
    let limit = 4 * 1024 * 1024;
    assert!(kept <= limit && kept > limit - 4096, "{kept}");
    // Then one notice, and still the final report.
    assert!(matches!(&stored[shown], ErrorReported { message } if message.contains("not shown")));
    assert_eq!(stored[shown + 1..], [used()]);
}

#[tokio::test]
async fn an_error_after_the_limit_is_stored_exactly_once() {
    let part = "x".repeat(1024);
    let mut messages = vec![init()];
    messages.extend((0..5 * 1024).map(|i| text(&format!("m{i}"), &part)));
    messages.push(
        json!({"type": "result", "subtype": "error_during_execution",
        "is_error": true, "result": "Out of credit"}),
    );

    let (stored, state, outcome) = printed(&lines(&messages), "", 1).await;

    assert_eq!((state, outcome), (SessionState::Failed, RunOutcome::Failed));
    let errors = stored.iter().filter(|p| matches!(p, ErrorReported { .. }));
    let errors: Vec<_> = errors.collect();
    // The notice about the limit, and the error that the result and the end both carry.
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert_eq!(errors[1], &error("Out of credit"));
}

#[tokio::test]
async fn one_large_line_is_read() {
    let long = "x".repeat(300 * 1024);
    let output = lines(&[init(), text("m1", &long), success()]);
    let (stored, state, outcome) = printed(&output, "", 0).await;
    assert_eq!((state, outcome), SUCCEEDED);
    let shown = stored.iter().filter_map(|p| match p {
        OutputAdded { text } => Some(text.as_str()),
        _ => None,
    });
    assert_eq!(shown.collect::<String>(), long);
}

#[tokio::test]
async fn a_line_over_16_mib_ends_the_run() {
    let output = lines(&[init(), text("m1", &"x".repeat(LINE_LIMIT)), success()]);
    let run = Started::new(limits(), |script, folder| {
        script.claims = Some(RunOutcome::Succeeded);
        printing(folder, &output, "", 0);
    });
    let (stored, state, outcome) = run.await.finish().await;
    assert_eq!((state, outcome), UNKNOWN);
    assert!(matches!(&stored[..], [ErrorReported { message }] if message.contains("too long")));
}

#[tokio::test]
async fn a_line_is_limited_while_it_is_read() {
    // This line never ends.
    let endless = tokio::io::repeat(b'x');
    let end = read_lines(endless, |_| panic!("no line is complete")).await;
    assert_eq!(end, ReadEnd::TooLong);

    let mut longest = vec![b'x'; LINE_LIMIT];
    longest.extend(b"\nlast");
    let mut read = vec![];
    let end = read_lines(&longest[..], |line| {
        read.push(line.len());
        ControlFlow::Continue(())
    })
    .await;
    assert_eq!((end, read), (ReadEnd::Complete, vec![LINE_LIMIT, 4]));
}

#[tokio::test]
async fn a_repeated_message_uuid_is_stored_once() {
    let messages = [
        init(),
        text("m1", "one"),
        text("m2", "same"),
        text("m3", "same"),
        text("m1", "one"),
        success(),
    ];
    let (stored, state, outcome) = printed(&lines(&messages), "", 0).await;
    assert_eq!((state, outcome), SUCCEEDED);
    assert_eq!(
        stored,
        [output("one"), output("same"), output("same"), used()]
    );
}

#[tokio::test]
async fn a_tool_result_before_its_call_is_stored_and_does_not_fail() {
    let result = json!({"type": "user", "uuid": "m1", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "call-1", "content": "x"}]}});
    let call = json!({"type": "assistant", "uuid": "m2", "message": {"content": [
        {"type": "tool_use", "id": "call-1", "name": "Read", "input": {"file_path": "a"}}]}});
    let output = lines(&[init(), result, call, success()]);
    let (stored, state, outcome) = printed(&output, "", 0).await;
    assert_eq!((state, outcome), SUCCEEDED);
    let finished = ToolFinished {
        call_id: "call-1".into(),
        outcome: ToolOutcome::Succeeded,
    };
    let started = ToolStarted {
        call_id: "call-1".into(),
        tool: "Read".into(),
        target: "a".into(),
    };
    assert_eq!(stored, [finished, started, used()]);
}

/// The results of a run without a login, and of one that reached its budget.
fn failures() -> [(Value, &'static str); 2] {
    [
        (
            json!({"type": "result", "subtype": "success", "is_error": true,
                "api_error": "no_credential", "result": "Not logged in · Please run /login"}),
            "Not logged in · Please run /login",
        ),
        (
            json!({"type": "result", "subtype": "error_max_budget_usd", "is_error": true,
                "errors": ["Reached maximum budget ($5.00)"]}),
            "Reached maximum budget ($5.00)",
        ),
    ]
}

#[tokio::test]
async fn an_api_error_is_a_failure_even_when_its_subtype_is_success() {
    for (result, expected) in failures() {
        let output = lines(&[init(), result.clone()]);
        let (stored, state, outcome) = printed(&output, "noise", 1).await;
        let failed = (SessionState::Failed, RunOutcome::Failed);
        assert_eq!((state, outcome), failed, "{result}");
        // Once, although both the result and the end of the run carry it.
        assert_eq!(stored, [error(expected)]);
    }
}

#[tokio::test]
async fn a_success_that_ends_with_an_error_code_says_why_it_is_unknown() {
    let (stored, state, outcome) = printed(format!("{}\n", success()).as_bytes(), "noise", 1).await;
    assert_eq!((state, outcome), UNKNOWN);
    let expected =
        "The program reported success but then ended with an error, so its outcome is unknown.";
    assert_eq!(stored.last(), Some(&error(expected)));
}

#[test]
fn a_repeated_request_to_the_model_is_shown_without_its_details() {
    let retry = json!({"type": "system", "subtype": "api_retry", "attempt": 2,
        "error": "private"});
    assert_eq!(activity(&retry), [SessionEventPayload::RetryReported]);
}

#[test]
fn errors_array_is_used_when_result_has_no_text() {
    let result = |text: Value, errors: Value| {
        json!({"type": "result", "subtype": "success", "is_error": true,
            "result": text, "errors": errors})
    };
    for (result, expected) in [
        (result(json!(""), json!(["one", "", 5, "two"])), "one\ntwo"),
        (result(json!(null), json!(["one"])), "one"),
        (result(json!("text"), json!(["one"])), "text"),
        (result(json!(null), json!([])), "unknown error"),
    ] {
        assert_eq!(activity(&result), [error(expected)]);
        let facts = RunFacts {
            result: Some(result),
            ..Default::default()
        };
        assert_eq!(
            failure_text(&facts, Some(1), "noise").as_deref(),
            Some(expected)
        );
    }
}

#[tokio::test]
async fn a_run_without_a_result_reports_the_end_of_its_error_output() {
    // More than any pipe holds, so a process whose errors are not read would never end.
    let errors = format!("{}\nNo conversation found\n", "x".repeat(300_000));
    let (stored, state, outcome) = printed(&[], &errors, 1).await;
    assert_eq!((state, outcome), UNKNOWN);
    let [ErrorReported { message }] = &stored[..] else {
        panic!("{stored:?}")
    };
    assert!(message.ends_with("No conversation found"));
    assert_eq!(message.chars().count(), ERROR_TEXT_LIMIT);

    let done = RunFacts {
        result: Some(success()),
        ..Default::default()
    };
    assert_eq!(failure_text(&done, Some(0), "a warning"), None);
    assert_eq!(failure_text(&RunFacts::default(), Some(1), " \n"), None);
}

fn streamed(event: Value) -> Value {
    json!({"type": "stream_event", "uuid": Uuid::new_v4(), "event": event})
}

fn delta(text: &str) -> Value {
    streamed(json!({"type": "content_block_delta", "index": 0,
        "delta": {"type": "text_delta", "text": text}}))
}

#[tokio::test]
async fn partial_text_is_a_draft_and_never_an_event() {
    let message = streamed(json!({"type": "message_start", "message": {"id": "msg_1"}}));
    let block = streamed(json!({"type": "content_block_start", "index": 0}));
    let thinking = streamed(json!({"type": "content_block_delta",
        "delta": {"type": "thinking_delta", "thinking": "private"}}));
    let started = DraftText::MessageStarted("msg_1".into());
    assert_eq!(draft(&message), Some(started));
    assert_eq!(draft(&block), Some(DraftText::BlockStarted));
    assert_eq!(draft(&delta("Hel")), Some(DraftText::Added("Hel".into())));
    assert_eq!(draft(&thinking), None);
    assert_eq!(draft(&text("m1", "Hello")), None);

    let printed = lines(&[
        init(),
        message,
        block.clone(),
        thinking,
        delta("Hel"),
        delta("lo"),
        text("m1", "Hello"),
        block,
        delta("Bye"),
        text("m2", "Bye"),
        success(),
    ]);
    // Nothing reads the drafts while the run goes on, so a small queue is soon full.
    for (capacity, expected) in [(8, &["Hel", "Hello", "Bye"][..]), (1, &["Hel"][..])] {
        let (drafts, mut received) = mpsc::channel(capacity);
        let config = SupervisorConfig {
            drafts: Some(drafts),
            ..limits()
        };
        let run = Started::new(config, |_, folder| printing(folder, &printed, "", 0)).await;
        let session = run.session.clone();
        let (stored, state, outcome) = run.finish().await;
        assert_eq!((state, outcome), SUCCEEDED);
        assert_eq!(stored, [output("Hello"), output("Bye"), used()]);
        for text in expected {
            let draft = RunDraft {
                project_id: session.project_id,
                session_id: session.id,
                run_id: session.run_id,
                message_id: "msg_1".into(),
                text: (*text).into(),
            };
            assert_eq!(received.try_recv(), Ok(draft));
        }
        assert!(received.try_recv().is_err());
    }
}

#[tokio::test]
async fn a_draft_stops_growing_at_64_kib_and_starts_again_with_the_next_block() {
    const LIMIT: usize = 64 * 1024;
    let message = streamed(json!({"type": "message_start", "message": {"id": "msg_1"}}));
    let block = streamed(json!({"type": "content_block_start", "index": 0}));
    let half = "x".repeat(LIMIT / 2);
    let printed = lines(&[
        init(),
        message,
        block.clone(),
        delta(&half),
        delta(&half),
        delta("y"),
        delta("z"),
        block,
        delta("Bye"),
        success(),
    ]);
    let (drafts, mut received) = mpsc::channel(8);
    let config = SupervisorConfig {
        drafts: Some(drafts),
        ..limits()
    };
    let run = Started::new(config, |_, folder| printing(folder, &printed, "", 0)).await;
    let (_, state, outcome) = run.finish().await;
    assert_eq!((state, outcome), SUCCEEDED);
    let mut lengths = vec![];
    while let Ok(draft) = received.try_recv() {
        lengths.push(draft.text.len());
    }
    assert_eq!(lengths, [LIMIT / 2, LIMIT, 3]);
}

#[tokio::test]
async fn unknown_message_types_are_ignored() {
    let new = json!({"type": "new_kind", "uuid": "m1", "message": {"content": [
        {"type": "text", "text": "x"}]}});
    let mut output = lines(&[init(), new]);
    output.extend(b"\r\n");
    output.extend(lines(&[json!({"no": "type"}), json!([1]), success()]));
    let (stored, state, outcome) = printed(&output, "", 0).await;
    assert_eq!((state, outcome), SUCCEEDED);
    assert_eq!(stored, [used()]);
}

#[tokio::test]
async fn a_run_in_doubt_is_unknown_even_when_its_adapter_claims_success() {
    let mut broken = lines(&[init()]);
    broken.extend(b"not json\n");
    broken.extend(lines(&[success()]));
    let rejected = (Some("not supported".into()), lines(&[init(), success()]));
    for (rejects, output) in [(None, broken), rejected] {
        let run = Started::new(limits(), |script, folder| {
            script.claims = Some(RunOutcome::Succeeded);
            script.rejects = rejects;
            printing(folder, &output, "", 0);
        });
        let (stored, state, outcome) = run.await.finish().await;
        assert_eq!((state, outcome), UNKNOWN);
        let Some(ErrorReported { message }) = stored.last() else {
            panic!("{stored:?}")
        };
        assert!(!message.contains("Finished"), "{message}");
    }
}

#[tokio::test]
async fn a_rejected_message_shows_the_exact_reason() {
    let output = lines(&[init(), success()]);
    let long = "é".repeat(ERROR_TEXT_LIMIT + 1);
    let short = format!("{}…", "é".repeat(ERROR_TEXT_LIMIT - 1));
    let generic = "Devpulse ended this run because of what it reported. Its outcome is unknown.";
    for (reason, expected) in [
        ("Unexpected settings.", "Unexpected settings."),
        (" ", generic),
        (&long, &short),
    ] {
        let run = Started::new(limits(), |script, folder| {
            script.rejects = Some(reason.into());
            printing(folder, &output, "noise", 0);
        });
        let (stored, state, outcome) = run.await.finish().await;
        assert_eq!((state, outcome), UNKNOWN);
        assert_eq!(stored, [error(expected)]);
    }
}

#[tokio::test]
async fn a_final_text_that_cannot_be_stored_does_not_hold_back_the_end() {
    let long = "é".repeat(ERROR_TEXT_LIMIT + 1);
    let short = format!("{}…", "é".repeat(ERROR_TEXT_LIMIT - 1));
    for (text, expected) in [("", "This run ended with an error."), (&long, &short)] {
        let run = Started::new(limits(), |script, folder| {
            script.final_text = Some(text.into());
            printing(folder, &lines(&[init(), success()]), "", 0);
        });
        let (stored, state, outcome) = run.await.finish().await;
        assert_eq!((state, outcome), SUCCEEDED);
        assert_eq!(stored, [used(), error(expected)]);
    }
}

const HELPER_LOST: &str = "The approval helper stopped during this run, so its outcome is unknown.";

#[tokio::test]
async fn a_run_that_lost_its_helper_cannot_claim_it_finished() {
    for claim in [RunOutcome::Succeeded, RunOutcome::Denied] {
        let run = Started::new(limits(), |script, _| {
            script.simulate = Some(Scenario::HelperLost);
            script.claims = Some(claim);
        });
        let (stored, state, outcome) = run.await.finish().await;
        assert_eq!((state, outcome), UNKNOWN);
        assert_eq!(stored.last(), Some(&error(HELPER_LOST)));
    }
}

#[tokio::test]
async fn a_failure_the_provider_reported_stands_after_the_helper_is_lost() {
    let run = Started::new(limits(), |script, _| {
        script.simulate = Some(Scenario::HelperLost);
    });
    let (stored, state, outcome) = run.await.finish().await;
    assert_eq!((state, outcome), (SessionState::Failed, RunOutcome::Failed));
    assert!(stored.contains(&error("error_during_execution")));
    assert!(!stored.contains(&error(HELPER_LOST)));
}

#[tokio::test]
async fn an_automatic_denial_must_be_confirmed() {
    let run = Started::new(limits(), |script, _| {
        // It hangs up instead of confirming, then reports success.
        script.simulate = Some(Scenario::UnconfirmedAnswer);
        script.denies = true;
    });
    let (stored, state, outcome) = run.await.finish().await;
    assert_eq!((state, outcome), UNKNOWN);
    assert_eq!(stored.last(), Some(&error(HELPER_LOST)));
}

#[tokio::test]
async fn slow_storage_after_a_confirmed_expiry_stays_denied() {
    let config = SupervisorConfig {
        approval_deadline: Duration::from_millis(300),
        exit_limit: Duration::from_secs(1),
        ..limits()
    };
    let run = Started::new(config, |script, folder| {
        script.simulate = Some(Scenario::Normal);
        std::fs::write(folder.join("example.txt"), "status: draft\n").unwrap();
    });
    let mut run = run.await;
    // The withdrawal is not stored before the run is over.
    let mut unsaved = None;
    let (error, outcome) = loop {
        let report = timeout(LONG, run.reports.recv()).await.unwrap().unwrap();
        let withdrawn = |event: &ProviderEvent| matches!(event.payload, ApprovalWithdrawn { .. });
        if report.events.iter().any(withdrawn) {
            unsaved = Some(report.recorded);
            continue;
        }
        let _ = report.recorded.send(Ok(()));
        let mut error = None;
        let mut end = None;
        for event in report.events {
            match event.payload {
                ErrorReported { message } => error = Some(message),
                StateChanged { state, outcome } => end = Some((state, outcome)),
                _ => {}
            }
        }
        if let Some(end) = end {
            break (error, end);
        }
    };
    assert!(unsaved.is_some(), "the request expired");
    assert_eq!(outcome, (SessionState::Idle, RunOutcome::Refused));
    assert_eq!(error, None);
}

/// Waits for a request and approves it once `delay` has passed.
async fn approve(run: &mut Started, delay: Duration) -> Result<(), SessionError> {
    let stored = run
        .stored_until(|payload| matches!(payload, ApprovalAsked { .. }))
        .await;
    let Some(ApprovalAsked { approval }) = stored.last() else {
        unreachable!()
    };
    sleep(delay).await;
    let reply = CommandKind::Reply {
        approval_id: approval.id,
        expected_revision: 1,
        decision: Decision::Once,
    };
    let reply = operation(&run.session, reply);
    let answered = run.provider.dispatch(reply, run.session.clone()).await;
    answered.map(|_| ())
}

#[tokio::test]
async fn an_uncertain_approval_is_unknown_even_when_its_adapter_claims_success() {
    let run = Started::new(limits(), |script, _| {
        script.simulate = Some(Scenario::UnconfirmedAnswer);
        script.claims = Some(RunOutcome::Succeeded);
    });
    let mut run = run.await;
    assert!(approve(&mut run, Duration::ZERO).await.is_err());
    let (stored, state, outcome) = run.finish().await;
    assert_eq!((state, outcome), UNKNOWN);
    assert!(!stored.contains(&error("Finished successfully.")));
}

#[tokio::test]
async fn a_process_that_goes_silent_is_ended_with_an_unknown_outcome() {
    let config = SupervisorConfig {
        stall_limit: Duration::from_millis(500),
        ..limits()
    };
    let run = Started::new(config, |script, _| {
        script.simulate = Some(Scenario::Stall);
        script.claims = Some(RunOutcome::Succeeded);
    });
    let (stored, state, outcome) = run.await.finish().await;
    assert_eq!((state, outcome), UNKNOWN);
    assert!(matches!(
        &stored[..],
        [OutputAdded { .. }, ErrorReported { message }] if message.contains("printed nothing")
    ));
}

#[tokio::test]
async fn a_waiting_approval_does_not_count_as_silence() {
    let stall_limit = Duration::from_secs(3);
    let config = SupervisorConfig {
        stall_limit,
        ..limits()
    };
    let run = Started::new(config, |script, folder| {
        script.simulate = Some(Scenario::Normal);
        std::fs::write(folder.join("example.txt"), "status: draft\n").unwrap();
    });
    let mut run = run.await;
    let longer = stall_limit + Duration::from_millis(1500);
    approve(&mut run, longer).await.unwrap();
    let (_, state, outcome) = run.finish().await;
    assert_eq!((state, outcome), SUCCEEDED);
}

const START: Duration = Duration::from_secs(60);
const STALL: Duration = Duration::from_secs(600);
const SECOND: Duration = Duration::from_secs(1);

/// The next limit that is passed, and after how long.
async fn overdue(pace: &Pace) -> (Overdue, Duration) {
    let began = Instant::now();
    (pace.overdue(START, STALL).await, began.elapsed())
}

/// Whether no limit is passed during `time`.
async fn on_time(pace: &Pace, time: Duration) -> bool {
    timeout(time, pace.overdue(START, STALL)).await.is_err()
}

fn assert_about(actual: (Overdue, Duration), limit: Overdue, after: Duration) {
    // Tokio's timers are exact to a millisecond.
    let exact = actual.1.abs_diff(after) <= Duration::from_millis(2);
    assert!(actual.0 == limit && exact, "{actual:?}");
}

#[tokio::test(start_paused = true)]
async fn a_run_must_start_in_time_whatever_else_it_prints() {
    let pace = Pace::new();
    advance(START - SECOND).await;
    pace.output();
    assert_about(overdue(&pace).await, Overdue::Start, SECOND);
}

#[tokio::test(start_paused = true)]
async fn a_started_run_is_overdue_only_after_silence() {
    let pace = Pace::new();
    pace.output();
    pace.started();
    assert!(on_time(&pace, STALL - SECOND).await);
    pace.output();
    assert_about(overdue(&pace).await, Overdue::Stall, STALL);
}

#[tokio::test(start_paused = true)]
async fn an_approval_pauses_the_silence_and_restarts_it() {
    let pace = Pace::new();
    pace.output();
    pace.started();
    assert!(on_time(&pace, STALL - SECOND).await);
    let waiting = pace.waiting();
    assert!(on_time(&pace, STALL * 5).await);
    // The approval ends while something already waits for the limit, as in the supervisor.
    let (late, ()) = tokio::join!(overdue(&pace), async {
        sleep(STALL * 2).await;
        drop(waiting);
    });
    assert_about(late, Overdue::Stall, STALL * 3);
}
