#![cfg(debug_assertions)]

use std::{path::Path, process::Command};

/// The fields of an exported type, without its comments.
fn fields<'a>(bindings: &'a str, kind: &str) -> Vec<&'a str> {
    let start = format!("export type {kind} = {{");
    let (_, body) = bindings.split_once(&start).unwrap();
    let (body, _) = body.split_once("\n}").unwrap();
    let lines = body.lines().map(str::trim);
    lines
        .filter(|line| !line.starts_with(['/', '*']))
        .filter_map(|line| Some(line.split_once(':')?.0))
        .collect()
}

#[test]
fn rust_command_contract_generates_current_typescript_bindings() {
    let directory = tempfile::tempdir().unwrap();
    let generated_path = directory.path().join("bindings.ts");
    // The Windows app manifest activates Common Controls v6; a bare test harness does not.
    let output = Command::new(env!("CARGO_BIN_EXE_devpulse-desktop"))
        .arg("--export-bindings")
        .arg(&generated_path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let generated = std::fs::read_to_string(generated_path).unwrap();
    for entry in [
        "getProjectPlan:",
        "saveProjectTask:",
        "deleteProjectTask:",
        "saveProjectMilestone:",
        "deleteProjectMilestone:",
        "listReminderInbox:",
        "dismissReminder:",
        "snoozeReminder:",
        "planningChanged:",
        "getClaudeReadiness:",
        "getSessionGrant:",
        "setSessionEnabled:",
        "listCodingSessions:",
        "linkTaskSession:",
        "startCodingSession:",
        "resumeCodingSession:",
        "stopCodingSession:",
        "deleteCodingSession:",
        "getSessionSnapshot:",
        "getSessionEvents:",
        "listSessionApprovals:",
        "replySessionApproval:",
        "sessionsChanged:",
        "sessionDraft:",
        "listMonitorHistory:",
        "checkMonitors:",
        "monitorsChecked:",
    ] {
        assert!(generated.contains(entry), "missing monitoring IPC: {entry}");
    }
    for entry in [
        "listTerraformRuns:",
        "previewTerraform:",
        "getTerraformTarget:",
        "selectTerraformDirectory:",
        "listTerraformModules:",
    ] {
        assert!(generated.contains(entry), "missing Terraform IPC: {entry}");
    }
    for entry in [
        "getGitCommitActivity:",
        "getProjectActivity:",
        "getActionsRunDetail:",
        "getProjectNote:",
        "saveProjectNote:",
        "getStartupState:",
        "setStartupEnabled:",
    ] {
        assert!(
            generated.contains(entry),
            "missing delivery overview IPC: {entry}"
        );
    }
    for entry in ["applyTerraform:", "destroyTerraform:", "runTerraform:"] {
        assert!(
            !generated.contains(entry),
            "unexpected Terraform IPC: {entry}"
        );
    }
    // Nothing about the account or the computer reaches the window.
    for (kind, expected) in [
        (
            "ClaudeReadiness_Serialize",
            vec!["state", "version", "verified_version", "not_passed_on"],
        ),
        (
            "SessionDraft",
            vec!["session_id", "run_id", "message_id", "text"],
        ),
    ] {
        assert_eq!(fields(&generated, kind), expected, "{kind}");
    }
    let committed =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/bindings.ts"))
            .unwrap();
    assert!(
        committed.replace("\r\n", "\n") == generated.replace("\r\n", "\n"),
        "run cargo run -p devpulse-desktop -- --export-bindings"
    );
}
