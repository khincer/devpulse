//! Decides whether a permission request can be shown to the user completely. Anything that
//! cannot is denied; nothing is shortened and then offered for approval.
use devpulse_core::ApprovalDetail;
use serde_json::{Map, Value};

use crate::{approval_ipc::ApprovalRequest, claude_policy::TargetState, hidden_text::is_hidden};

const LINE_LIMIT: usize = 1024;

#[derive(Debug, PartialEq, Eq)]
pub struct Shown {
    pub action: String,
    /// Kept in the event log. The simulator has one `field: JSON value` line for every field
    /// of the request, and Claude the path only.
    pub resources: Vec<String>,
    /// The change itself, which never enters the event log.
    pub detail: Option<ApprovalDetail>,
    /// What the change was shown for. It must be the same when the change is approved.
    pub target: Option<TargetState>,
}

pub fn present(request: &ApprovalRequest) -> Result<Shown, &'static str> {
    let (required, optional): (&[&str], &[&str]) = match request.tool_name.as_str() {
        "Edit" => (&["file_path", "old_string", "new_string"], &["replace_all"]),
        "Write" => (&["file_path", "content"], &[]),
        _ => return Err("Devpulse does not allow this tool."),
    };
    const UNREADABLE: &str = "Devpulse could not read this request.";
    let input: &Map<String, Value> = request.input.as_object().ok_or(UNREADABLE)?;
    let known = |key: &String| required.contains(&key.as_str()) || optional.contains(&key.as_str());
    if !input.keys().all(known) {
        return Err(UNREADABLE);
    }
    let mut resources = vec![];
    for key in required {
        let text = input.get(*key).and_then(Value::as_str).ok_or(UNREADABLE)?;
        if *key == "file_path" && !is_plain_relative(text) {
            return Err("Devpulse only allows files inside the run folder.");
        }
        if text.chars().any(is_hidden) {
            return Err("The request contains text that cannot be displayed.");
        }
        resources.push(format!("{key}: {}", Value::from(text)));
    }
    for key in optional {
        match input.get(*key) {
            None => {}
            Some(Value::Bool(value)) => resources.push(format!("{key}: {value}")),
            Some(_) => return Err(UNREADABLE),
        }
    }
    if resources
        .iter()
        .any(|line| line.chars().count() > LINE_LIMIT)
    {
        return Err("The request is too large to display in full.");
    }
    Ok(Shown {
        action: format!("Simulated {} of a private file", request.tool_name),
        resources,
        detail: None,
        target: None,
    })
}

pub(crate) fn is_plain_relative(path: &str) -> bool {
    path.split(['/', '\\']).all(|part| {
        let stem = part.split('.').next().unwrap_or_default().trim_end();
        let device = matches!(
            stem.to_ascii_uppercase().as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || stem.split_at_checked(3).is_some_and(|(name, number)| {
            let mut number = number.chars();
            ["COM", "LPT"].iter().any(|s| s.eq_ignore_ascii_case(name))
                && matches!(number.next(), Some('0'..='9' | '¹' | '²' | '³'))
                && number.next().is_none()
        });
        !part.is_empty()
            && !part.ends_with(['.', ' '])
            && !part.contains(|c: char| c.is_control() || "<>:\"|?*".contains(c))
            && !device
    })
}
