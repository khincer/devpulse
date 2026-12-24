//! What each kind of provider message becomes. The messages are written by hand from the
//! documented format; none was recorded from a real Claude run.
#![cfg(windows)]
use SessionEventPayload::*;
use devpulse_core::*;
use devpulse_desktop::run_stream::activity;
use serde_json::{Value, json};
use uuid::Uuid;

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
