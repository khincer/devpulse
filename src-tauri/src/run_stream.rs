//! Reads one message of a provider's `stream-json` output as activity to show. Only text,
//! tool calls, usage and errors are shown. File contents, tool results, a tool's other
//! arguments and the model's thinking are left out, and unknown messages are ignored.
use devpulse_core::{
    ERROR_TEXT_LIMIT, OUTPUT_TEXT_LIMIT, SessionEventPayload, TOOL_NAME_LIMIT, TOOL_TARGET_LIMIT,
    ToolOutcome,
};
use serde_json::Value;

/// The arguments that say what a tool works on.
const TARGETS: [&str; 4] = ["file_path", "notebook_path", "path", "pattern"];

/// Every returned payload fits the limits of a stored event.
pub fn activity(message: &Value) -> Vec<SessionEventPayload> {
    match message["type"].as_str() {
        Some("assistant") => blocks(message).flat_map(said).collect(),
        Some("user") => blocks(message).filter_map(finished).collect(),
        Some("result") => used(message).into_iter().chain(failed(message)).collect(),
        _ => vec![],
    }
}

fn blocks(message: &Value) -> impl Iterator<Item = &Value> {
    let content = message["message"]["content"].as_array();
    content.into_iter().flatten()
}

fn said(block: &Value) -> Vec<SessionEventPayload> {
    match block["type"].as_str() {
        Some("text") => {
            let text: Vec<char> = block["text"].as_str().unwrap_or_default().chars().collect();
            text.chunks(OUTPUT_TEXT_LIMIT)
                .map(|part| SessionEventPayload::OutputAdded {
                    text: part.iter().collect(),
                })
                .collect()
        }
        Some("tool_use") => started(block).into_iter().collect(),
        _ => vec![],
    }
}

fn started(block: &Value) -> Option<SessionEventPayload> {
    let input = &block["input"];
    let target = TARGETS.iter().find_map(|name| input[name].as_str());
    Some(SessionEventPayload::ToolStarted {
        call_id: call_id(&block["id"])?,
        tool: shorten(filled(&block["name"])?, TOOL_NAME_LIMIT),
        target: shorten(target.unwrap_or_default(), TOOL_TARGET_LIMIT),
    })
}

fn finished(block: &Value) -> Option<SessionEventPayload> {
    if block["type"] != "tool_result" {
        return None;
    }
    Some(SessionEventPayload::ToolFinished {
        call_id: call_id(&block["tool_use_id"])?,
        outcome: if block["is_error"] == true {
            ToolOutcome::Failed
        } else {
            ToolOutcome::Succeeded
        },
    })
}

/// Input includes what was written to and read from the prompt cache. The cost is the
/// provider's own estimate.
fn used(result: &Value) -> Option<SessionEventPayload> {
    let usage = result["usage"].as_object()?;
    let tokens = |names: &[&str]| {
        let counts = names.iter().filter_map(|name| usage.get(*name)?.as_u64());
        let total = counts.fold(0, u64::saturating_add);
        u32::try_from(total).unwrap_or(u32::MAX)
    };
    Some(SessionEventPayload::UsageReported {
        input_tokens: tokens(&[
            "input_tokens",
            "cache_creation_input_tokens",
            "cache_read_input_tokens",
        ]),
        output_tokens: tokens(&["output_tokens"]),
        cost_microusd: result["total_cost_usd"]
            .as_f64()
            .map(|dollars| (dollars * 1e6).round() as u32),
    })
}

fn failed(result: &Value) -> Option<SessionEventPayload> {
    let subtype = result["subtype"].as_str().unwrap_or_default();
    if result["is_error"] != true && !subtype.starts_with("error_") {
        return None;
    }
    let message = filled(&result["result"]).or(filled(&result["subtype"]));
    Some(SessionEventPayload::ErrorReported {
        message: shorten(message.unwrap_or("unknown error"), ERROR_TEXT_LIMIT),
    })
}

fn filled(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

/// A shortened identity could match another call, so one that does not fit is not used.
fn call_id(value: &Value) -> Option<String> {
    filled(value)
        .filter(|id| id.chars().count() <= TOOL_NAME_LIMIT)
        .map(Into::into)
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.into();
    }
    text.chars().take(limit - 1).chain(['…']).collect()
}
