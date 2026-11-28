use std::{
    env,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use async_trait::async_trait;
use devpulse_core::{CoreError, GitStatusReport, ProjectRootResolver, VcsInspector};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

use crate::LocalProjectRoot;

const STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const STATUS_OUTPUT_LIMIT: u64 = 8 * 1024 * 1024;

pub struct GitInspector {
    executable: Option<PathBuf>,
}

impl GitInspector {
    pub fn discover() -> Self {
        let name = if cfg!(windows) { "git.exe" } else { "git" };
        let executable = env::var_os("PATH").and_then(|path| {
            env::split_paths(&path)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(name))
                .find(|candidate| candidate.is_file())
        });
        Self { executable }
    }
}

#[async_trait]
impl VcsInspector for GitInspector {
    async fn inspect(&self, root: &Path) -> Result<GitStatusReport, CoreError> {
        let executable = self.executable.as_ref().ok_or(CoreError::CliNotFound)?;
        if LocalProjectRoot.resolve(root).await? != root {
            return Err(CoreError::InvalidProjectFolder);
        }
        if !tokio::fs::metadata(root.join(".git"))
            .await
            .is_ok_and(|meta| meta.is_dir() || meta.is_file())
        {
            return Err(CoreError::NotGitRoot);
        }

        let mut command = Command::new(executable);
        command
            .current_dir(root)
            .args([
                "--no-optional-locks",
                "--git-dir=.git",
                "--work-tree=.",
                "-c",
                "core.fsmonitor=false",
                "status",
                "--porcelain=v2",
                "--branch",
                "--ahead-behind",
                "--untracked-files=normal",
                "--ignore-submodules=all",
                "-z",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        for (key, _) in env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                command.env_remove(key);
            }
        }

        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

        timeout(STATUS_TIMEOUT, read_status(command))
            .await
            .map_err(|_| CoreError::CliTimeout)?
    }
}

async fn read_status(mut command: Command) -> Result<GitStatusReport, CoreError> {
    let mut child = command.spawn().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => CoreError::CliNotFound,
        _ => CoreError::CliExecutionFailed,
    })?;
    let stdout = child.stdout.take().ok_or(CoreError::CliExecutionFailed)?;
    let mut output = Vec::new();
    let size = stdout
        .take(STATUS_OUTPUT_LIMIT + 1)
        .read_to_end(&mut output)
        .await
        .map_err(|_| CoreError::CliExecutionFailed)?;
    if size as u64 > STATUS_OUTPUT_LIMIT {
        return Err(CoreError::CliExecutionFailed);
    }
    if !child.wait().await.is_ok_and(|status| status.success()) {
        return Err(CoreError::CliExecutionFailed);
    }
    parse_status(&output)
}

fn parse_status(output: &[u8]) -> Result<GitStatusReport, CoreError> {
    let invalid = CoreError::CliExecutionFailed;
    let mut report = GitStatusReport::default();
    let mut head_seen = false;
    let mut oid_seen = false;
    let mut records = output
        .strip_suffix(b"\0")
        .ok_or(invalid)?
        .split(|byte| *byte == 0);

    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix(b"# ") {
            let header = String::from_utf8_lossy(header);
            let (key, value) = header.split_once(' ').ok_or(invalid)?;
            match key {
                "branch.head" => {
                    head_seen = true;
                    report.branch = (value != "(detached)").then(|| value.to_owned());
                }
                "branch.oid" => {
                    oid_seen = true;
                    report.head = (value != "(initial)").then(|| value.to_owned());
                }
                "branch.upstream" => report.upstream = Some(value.to_owned()),
                "branch.ab" => {
                    let (ahead, behind) = value.split_once(' ').ok_or(invalid)?;
                    report.ahead = ahead
                        .strip_prefix('+')
                        .ok_or(invalid)?
                        .parse()
                        .map_err(|_| invalid)?;
                    report.behind = behind
                        .strip_prefix('-')
                        .ok_or(invalid)?
                        .parse()
                        .map_err(|_| invalid)?;
                    report.divergence_known = true;
                }
                _ => {}
            }
        } else {
            match record {
                [b'1' | b'2', b' ', staged, unstaged, b' ', ..] => {
                    report.staged += u32::from(*staged != b'.');
                    report.unstaged += u32::from(*unstaged != b'.');
                    if record[0] == b'2' && records.next().is_none() {
                        return Err(invalid);
                    }
                }
                [b'u', b' ', ..] => report.conflicted += 1,
                [b'?', b' ', ..] => report.untracked += 1,
                [b'!', b' ', ..] => {}
                _ => return Err(invalid),
            }
        }
    }

    if head_seen && oid_seen {
        Ok(report)
    } else {
        Err(invalid)
    }
}

#[cfg(test)]
#[path = "git_tests.rs"]
mod tests;
