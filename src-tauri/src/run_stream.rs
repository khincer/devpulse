//! Reads a provider's `stream-json` output, and each message as activity to show. Only text,
//! tool calls, usage and errors are shown. File contents, tool results, a tool's other
//! arguments and the model's thinking are left out, and unknown messages are ignored.
use std::ops::ControlFlow;

use devpulse_core::{
    ERROR_TEXT_LIMIT, OUTPUT_TEXT_LIMIT, RunOutcome, SessionEventPayload, TOOL_NAME_LIMIT,
    TOOL_TARGET_LIMIT, ToolOutcome,
};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

use crate::run_output::RunFacts;

/// The longest line that is read, in bytes.
pub const LINE_LIMIT: usize = 16 * 1024 * 1024;
/// How much of the end of the error output is kept, in bytes.
const ERROR_OUTPUT_LIMIT: usize = 8 * 1024;

/// The arguments that say what a tool works on.
const TARGETS: [&str; 4] = ["file_path", "notebook_path", "path", "pattern"];

/// Why reading ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadEnd {
    Complete,
    /// `on_line` asked for it.
    Stopped,
    /// A line exceeds [`LINE_LIMIT`].
    TooLong,
    Failed,
}

/// Passes each line on without its line break. Never holds more than one line.
pub async fn read_lines(
    stdout: impl AsyncRead + Unpin,
    mut on_line: impl FnMut(&[u8]) -> ControlFlow<()>,
) -> ReadEnd {
    let mut stdout = BufReader::new(stdout);
    loop {
        // New for each line, so that a long one does not keep its memory.
        let mut line = vec![];
        let mut limited = (&mut stdout).take(LINE_LIMIT as u64 + 1);
        match limited.read_until(b'\n', &mut line).await {
            Ok(0) => return ReadEnd::Complete,
            Ok(_) => {}
            Err(_) => return ReadEnd::Failed,
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        } else if line.len() > LINE_LIMIT {
            return ReadEnd::TooLong;
        }
        if on_line(&line).is_break() {
            return ReadEnd::Stopped;
        }
    }
}

/// Reads error output until it ends, so the process never waits for it, and returns the last
/// 8 KiB.
pub async fn read_errors(mut stderr: impl AsyncRead + Unpin) -> String {
    let mut kept = vec![];
    let mut part = [0; 4096];
    while let Ok(read @ 1..) = stderr.read(&mut part).await {
        kept.extend_from_slice(&part[..read]);
        kept.drain(..kept.len().saturating_sub(ERROR_OUTPUT_LIMIT));
    }
    String::from_utf8_lossy(&kept).into_owned()
}

/// How a run ended, from its exit code and what it reported. Only a complete, successful
/// result counts as success; anything missing or unreadable leaves the outcome unknown.
pub fn outcome(code: Option<i32>, facts: &RunFacts) -> RunOutcome {
    let result = facts.result.as_ref().filter(|_| !facts.unreadable);
    let Some(result) = result else {
        return RunOutcome::Unknown;
    };
    if is_failure(result) {
        return RunOutcome::Failed;
    }
    let completed = code == Some(0)
        && result["subtype"] == "success"
        && result["is_error"] == false
        && result["terminal_reason"] == "completed"
        && !facts.bridge_lost;
    if !completed {
        RunOutcome::Unknown
    } else if facts.denied {
        RunOutcome::Denied
    } else if facts.refused {
        RunOutcome::Refused
    } else {
        RunOutcome::Succeeded
    }
}

const FAILED_AFTERWARDS: &str =
    "The program reported success but then ended with an error, so its outcome is unknown.";

/// Why a run failed or its outcome is unknown, for the user: what its result or its exit code
/// says or, without a result, the end of its error output.
pub fn failure_text(facts: &RunFacts, code: Option<i32>, stderr: &str) -> Option<String> {
    if let Some(result) = &facts.result {
        return if is_failure(result) {
            Some(error_text(result))
        } else {
            (code != Some(0)).then(|| FAILED_AFTERWARDS.into())
        };
    }
    let text: Vec<char> = stderr.trim().chars().collect();
    let end = &text[text.len().saturating_sub(ERROR_TEXT_LIMIT)..];
    (!end.is_empty()).then(|| end.iter().collect())
}

/// Part of a message that is still being written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftText {
    /// The parts that follow belong to the message with this ID.
    MessageStarted(String),
    /// The text starts again. The complete text of the block before is a message of its own.
    BlockStarted,
    Added(String),
}

/// Reads one `stream_event` message, which [`activity`] ignores.
pub fn draft(message: &Value) -> Option<DraftText> {
    if message["type"] != "stream_event" {
        return None;
    }
    let event = &message["event"];
    match event["type"].as_str()? {
        "message_start" => {
            let id = call_id(&event["message"]["id"]);
            Some(DraftText::MessageStarted(id.unwrap_or_default()))
        }
        "content_block_start" => Some(DraftText::BlockStarted),
        "content_block_delta" if event["delta"]["type"] == "text_delta" => {
            let text = filled(&event["delta"]["text"])?;
            Some(DraftText::Added(text.into()))
        }
        _ => None,
    }
}

/// Every returned payload fits the limits of a stored event.
pub fn activity(message: &Value) -> Vec<SessionEventPayload> {
    match message["type"].as_str() {
        Some("assistant") => blocks(message).flat_map(said).collect(),
        Some("user") => blocks(message).filter_map(finished).collect(),
        Some("system") if message["subtype"] == "api_retry" => {
            vec![SessionEventPayload::RetryReported]
        }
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
    is_failure(result).then(|| SessionEventPayload::ErrorReported {
        message: error_text(result),
    })
}

/// An API error can have the subtype `success`.
pub(crate) fn is_failure(result: &Value) -> bool {
    let subtype = result["subtype"].as_str().unwrap_or_default();
    result["is_error"] == true || subtype.starts_with("error_")
}

fn error_text(result: &Value) -> String {
    let errors = result["errors"].as_array().into_iter().flatten();
    let errors: Vec<&str> = errors.filter_map(filled).collect();
    let errors = errors.join("\n");
    let text = filled(&result["result"])
        .or(Some(&*errors).filter(|errors| !errors.is_empty()))
        .or(filled(&result["subtype"]).filter(|subtype| *subtype != "success"));
    shorten(text.unwrap_or("unknown error"), ERROR_TEXT_LIMIT)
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

pub(crate) fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.into();
    }
    text.chars().take(limit - 1).chain(['…']).collect()
}
