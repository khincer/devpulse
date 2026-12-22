//! Registers the bundled `devpulse-mcp` helper with the local Codex CLI.
//!
//! Registration is explicit: nothing here runs unless the user asks for it in
//! Settings. Codex stays the owner of its own configuration; Devpulse only calls
//! `codex mcp add|get|remove`.

use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde::Serialize;
use specta::Type;
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

const SERVER_NAME: &str = "devpulse";

/// How the Devpulse helper relates to the local Codex installation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CodexConnection {
    /// No `codex` executable was found on PATH.
    CodexMissing,
    /// Codex exists but the helper next to the app executable does not.
    HelperMissing,
    NotConnected,
    /// Registered, but pointing at a different helper than this install.
    Stale,
    Connected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CodexError {
    CodexCommandFailed,
}

/// Returns the registered stdio command and whether it has extra arguments.
fn registered_command(json: &[u8]) -> Option<(String, bool)> {
    let value: serde_json::Value = serde_json::from_slice(json).ok()?;
    let transport = value.get("transport")?;
    if transport.get("type")?.as_str()? != "stdio" {
        return None;
    }
    let command = transport.get("command")?.as_str()?.to_owned();
    let has_args = transport
        .get("args")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|args| !args.is_empty());
    Some((command, has_args))
}

fn same_path(left: &str, right: &str) -> bool {
    let normalize = |path: &str| path.replace('/', "\\").to_lowercase();
    normalize(left) == normalize(right)
}

fn classify(registration: Option<(String, bool)>, helper: &Path) -> CodexConnection {
    match registration {
        None => CodexConnection::NotConnected,
        Some((command, has_args)) => {
            if !has_args && same_path(&command, &helper.to_string_lossy()) {
                CodexConnection::Connected
            } else {
                CodexConnection::Stale
            }
        }
    }
}

const HELPER_NAME: &str = if cfg!(windows) {
    "devpulse-mcp.exe"
} else {
    "devpulse-mcp"
};
const CODEX_TIMEOUT: Duration = Duration::from_secs(20);
const OUTPUT_LIMIT: u64 = 64 * 1024;

/// The helper that ships beside the app executable.
fn helper_path() -> Option<PathBuf> {
    let helper = env::current_exe().ok()?.with_file_name(HELPER_NAME);
    helper.is_file().then_some(helper)
}

fn find_codex() -> Option<PathBuf> {
    let search_path = env::var_os("PATH")?;
    let names: &[&str] = if cfg!(windows) {
        &["codex.exe", "codex.cmd"]
    } else {
        &["codex"]
    };
    env::split_paths(&search_path)
        .filter(|dir| dir.is_absolute())
        .find_map(|dir| {
            names
                .iter()
                .map(|name| dir.join(name))
                .find(|path| path.is_file())
        })
}

/// Runs `codex <args>` and returns stdout when it exits successfully.
async fn run_codex(codex: &Path, args: &[&OsStr]) -> Option<Vec<u8>> {
    let mut command = Command::new(codex);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let work = async {
        let mut bytes = Vec::new();
        stdout
            .take(OUTPUT_LIMIT)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        child.wait().await.ok()?.success().then_some(bytes)
    };
    timeout(CODEX_TIMEOUT, work).await.ok().flatten()
}

async fn current_status() -> CodexConnection {
    let Some(codex) = find_codex() else {
        return CodexConnection::CodexMissing;
    };
    let Some(helper) = helper_path() else {
        return CodexConnection::HelperMissing;
    };
    let registration = run_codex(
        &codex,
        &[
            "mcp".as_ref(),
            "get".as_ref(),
            SERVER_NAME.as_ref(),
            "--json".as_ref(),
        ],
    )
    .await
    .and_then(|json| registered_command(&json));
    classify(registration, &helper)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_codex_connection() -> CodexConnection {
    current_status().await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn connect_codex() -> Result<CodexConnection, CodexError> {
    match current_status().await {
        CodexConnection::Connected => return Ok(CodexConnection::Connected),
        CodexConnection::NotConnected | CodexConnection::Stale => {}
        _ => return Err(CodexError::CodexCommandFailed),
    }
    let (Some(codex), Some(helper)) = (find_codex(), helper_path()) else {
        return Err(CodexError::CodexCommandFailed);
    };
    // `add` refuses to overwrite, so clear any stale registration first.
    let _ = run_codex(
        &codex,
        &["mcp".as_ref(), "remove".as_ref(), SERVER_NAME.as_ref()],
    )
    .await;
    run_codex(
        &codex,
        &[
            "mcp".as_ref(),
            "add".as_ref(),
            SERVER_NAME.as_ref(),
            "--".as_ref(),
            helper.as_os_str(),
        ],
    )
    .await
    .ok_or(CodexError::CodexCommandFailed)?;
    match current_status().await {
        CodexConnection::Connected => Ok(CodexConnection::Connected),
        _ => Err(CodexError::CodexCommandFailed),
    }
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn disconnect_codex() -> Result<CodexConnection, CodexError> {
    let Some(codex) = find_codex() else {
        return Ok(CodexConnection::CodexMissing);
    };
    if current_status().await != CodexConnection::NotConnected {
        run_codex(
            &codex,
            &["mcp".as_ref(), "remove".as_ref(), SERVER_NAME.as_ref()],
        )
        .await
        .ok_or(CodexError::CodexCommandFailed)?;
    }
    Ok(current_status().await)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{CodexConnection, classify, registered_command};

    const HELPER: &str = r"C:\Users\me\AppData\Local\Devpulse\devpulse-mcp.exe";

    fn stdio(command: &str, args: &str) -> Vec<u8> {
        format!(
            r#"{{"name":"devpulse","enabled":true,"transport":{{"type":"stdio","command":{},"args":{args},"env":null}}}}"#,
            serde_json::to_string(command).unwrap()
        )
        .into_bytes()
    }

    #[test]
    fn reads_the_command_of_a_stdio_registration() {
        assert_eq!(
            registered_command(&stdio(HELPER, "[]")),
            Some((HELPER.to_owned(), false))
        );
        assert_eq!(
            registered_command(&stdio(HELPER, r#"["--flag"]"#)),
            Some((HELPER.to_owned(), true))
        );
    }

    #[test]
    fn ignores_registrations_that_are_not_stdio_or_malformed() {
        let http =
            br#"{"name":"devpulse","transport":{"type":"streamable_http","url":"http://x"}}"#;
        assert_eq!(registered_command(http), None);
        assert_eq!(registered_command(b"not json"), None);
        assert_eq!(registered_command(b""), None);
    }

    #[test]
    fn connected_only_when_command_matches_without_extra_args() {
        let helper = Path::new(HELPER);
        assert_eq!(
            classify(Some((HELPER.to_owned(), false)), helper),
            CodexConnection::Connected
        );
        assert_eq!(
            classify(Some((HELPER.to_ascii_uppercase(), false)), helper),
            CodexConnection::Connected,
            "Windows paths compare case-insensitively"
        );
        assert_eq!(
            classify(Some((HELPER.replace('\\', "/"), false)), helper),
            CodexConnection::Connected,
            "separator style does not matter"
        );
    }

    #[test]
    fn stale_when_another_helper_or_extra_args_are_registered() {
        let helper = Path::new(HELPER);
        assert_eq!(
            classify(Some((r"D:\old\devpulse-mcp.exe".to_owned(), false)), helper),
            CodexConnection::Stale
        );
        assert_eq!(
            classify(Some((HELPER.to_owned(), true)), helper),
            CodexConnection::Stale
        );
    }

    #[test]
    fn not_connected_without_a_registration() {
        assert_eq!(
            classify(None, Path::new(HELPER)),
            CodexConnection::NotConnected
        );
    }
}
