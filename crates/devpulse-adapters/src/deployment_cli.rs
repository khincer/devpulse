use std::{
    env,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use devpulse_core::ProviderError;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    time::timeout,
};
use zeroize::Zeroizing;

const CLI_TIMEOUT: Duration = Duration::from_secs(12);
const STDOUT_LIMIT: u64 = 4 * 1024 * 1024;
const STDERR_LIMIT: u64 = 64 * 1024;

pub(crate) fn neutral_cwd() -> Result<PathBuf, ProviderError> {
    #[cfg(windows)]
    let directory = env::var_os("SystemRoot").map(PathBuf::from);
    #[cfg(not(windows))]
    let directory = Some(PathBuf::from("/"));

    directory
        .filter(|path| path.is_absolute() && path.is_dir())
        .ok_or(ProviderError::RequestFailed)
}

pub(crate) fn resolve_tool(name: &str) -> Result<Command, ProviderError> {
    let paths = env::var_os("PATH").ok_or(ProviderError::CliNotFound)?;
    resolve_tool_from(name, &paths)
}

fn resolve_tool_from(name: &str, paths: &OsStr) -> Result<Command, ProviderError> {
    if !matches!(name, "git" | "gh" | "vercel" | "railway" | "aws") {
        return Err(ProviderError::CliNotFound);
    }
    let executable = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let directories = || env::split_paths(paths).filter(|dir| dir.is_absolute());
    for directory in directories() {
        let native = directory.join(&executable);
        if native.is_file() {
            return Ok(Command::new(native));
        }
        #[cfg(windows)]
        if let Some(command) = npm_tool(name, &directory, paths) {
            return Ok(command);
        }
    }
    Err(ProviderError::CliNotFound)
}

#[cfg(windows)]
fn npm_tool(name: &str, directory: &Path, paths: &OsStr) -> Option<Command> {
    let relative = match name {
        "vercel" => "node_modules/vercel/dist/vc.js",
        "railway" => "node_modules/@railway/cli/bin/railway.exe",
        _ => return None,
    };
    if !["cmd", "ps1"]
        .iter()
        .any(|suffix| directory.join(format!("{name}.{suffix}")).is_file())
    {
        return None;
    }
    let entry = directory.join(relative);
    let resolved = entry.canonicalize().ok()?;
    if !resolved.is_file() || !resolved.starts_with(directory.canonicalize().ok()?) {
        return None;
    }
    if name == "railway" {
        return Some(Command::new(entry));
    }
    let node = std::iter::once(directory.to_path_buf())
        .chain(env::split_paths(paths).filter(|dir| dir.is_absolute()))
        .map(|dir| dir.join("node.exe"))
        .find(|path| path.is_file())?;
    let mut command = Command::new(node);
    command.arg(entry);
    Some(command)
}

pub(crate) async fn run(mut command: Command, cwd: &Path) -> Result<Vec<u8>, ProviderError> {
    if !cwd.is_absolute() {
        return Err(ProviderError::RequestFailed);
    }
    command
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("CI", "1")
        .env("NO_COLOR", "1")
        .env("DO_NOT_TRACK", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
        .env_remove("GH_FORCE_TTY")
        .env_remove("GH_DEBUG")
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH");
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

    timeout(CLI_TIMEOUT, collect_output(command))
        .await
        .map_err(|_| ProviderError::TimedOut)?
}

async fn collect_output(mut command: Command) -> Result<Vec<u8>, ProviderError> {
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            ProviderError::CliNotFound
        } else {
            ProviderError::RequestFailed
        }
    })?;
    let out = child.stdout.take().ok_or(ProviderError::RequestFailed)?;
    let err = child.stderr.take().ok_or(ProviderError::RequestFailed)?;
    let (stdout, stderr) = tokio::try_join!(
        read_bounded(out, STDOUT_LIMIT),
        read_bounded(err, STDERR_LIMIT)
    )?;
    let stderr = Zeroizing::new(stderr);
    let status = child
        .wait()
        .await
        .map_err(|_| ProviderError::RequestFailed)?;
    if status.success() {
        Ok(stdout)
    } else {
        let stdout = Zeroizing::new(stdout);
        Err(classify_failure(&stdout, &stderr))
    }
}

async fn read_bounded(
    reader: impl AsyncRead + Unpin,
    limit: u64,
) -> Result<Vec<u8>, ProviderError> {
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| ProviderError::RequestFailed)?;
    if bytes.len() as u64 > limit {
        return Err(ProviderError::InvalidResponse);
    }
    Ok(bytes)
}

fn classify_failure(stdout: &[u8], stderr: &[u8]) -> ProviderError {
    let auth_markers = [
        "http 401",
        "401 unauthorized",
        "bad credentials",
        "auth login",
        "railway login",
        "vercel login",
        "not logged in",
        "not authenticated",
        "unauthenticated",
        "resource not accessible by",
        "unable to locate credentials",
        "could not find credentials",
        "invalidclienttokenid",
        "expiredtoken",
        "token has expired",
        "sso session",
        "accessdenied",
    ];
    if [stdout, stderr].iter().any(|stream| {
        auth_markers.iter().any(|marker| {
            stream
                .windows(marker.len())
                .any(|part| part.eq_ignore_ascii_case(marker.as_bytes()))
        })
    }) {
        ProviderError::AuthRequired
    } else {
        ProviderError::RequestFailed
    }
}

#[cfg(test)]
#[path = "deployment_cli_tests.rs"]
mod tests;
