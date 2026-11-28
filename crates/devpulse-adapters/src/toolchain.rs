use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde::Serialize;
use specta::Type;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    task::JoinSet,
    time::timeout,
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const OUTPUT_LIMIT: u64 = 8 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CliProbeState {
    Available,
    Unavailable,
    NotChecked,
    Failed,
}

#[derive(Debug, Serialize, Type)]
pub struct CliToolStatus {
    pub name: String,
    pub path: Option<String>,
    pub version: Option<String>,
    pub version_state: CliProbeState,
    pub auth_state: CliProbeState,
}

#[derive(Clone, Copy)]
struct Tool {
    name: &'static str,
    args: &'static [&'static str],
    npm_package: Option<&'static str>,
}

const TOOLS: [Tool; 9] = [
    tool("git", &["--version"]),
    tool("gh", &["--version"]),
    Tool {
        npm_package: Some("vercel"),
        ..tool("vercel", &["--version"])
    },
    Tool {
        npm_package: Some("@railway/cli"),
        ..tool("railway", &["--version"])
    },
    tool("aws", &["--version"]),
    tool("terraform", &["version", "-json"]),
    tool("docker", &["--version"]),
    tool("kubectl", &["version", "--client"]),
    tool("sqlite3", &["--version"]),
];

const fn tool(name: &'static str, args: &'static [&'static str]) -> Tool {
    Tool {
        name,
        args,
        npm_package: None,
    }
}

enum Executable {
    Native(PathBuf),
    Shim(PathBuf),
}

pub async fn inspect_toolchain() -> Vec<CliToolStatus> {
    let search_path = env::var_os("PATH").unwrap_or_default();
    let cwd = if cfg!(windows) {
        env::var_os("SystemRoot").map(PathBuf::from)
    } else {
        Some(PathBuf::from("/"))
    }
    .filter(|path| path.is_absolute() && path.is_dir());

    let mut tasks = JoinSet::new();
    let mut statuses = Vec::new();
    for (index, tool) in TOOLS.into_iter().enumerate() {
        let executable = discover(tool, &search_path);
        let shim_version = match &executable {
            Some(Executable::Shim(path)) => npm_manifest_version(tool, path).await,
            _ => None,
        };
        let version_state = match (&executable, &shim_version) {
            (None, _) => CliProbeState::Unavailable,
            (_, Some(_)) => CliProbeState::Available,
            _ => CliProbeState::NotChecked,
        };
        let path = match &executable {
            Some(Executable::Native(path) | Executable::Shim(path)) => {
                Some(path.to_string_lossy().into_owned())
            }
            None => None,
        };
        statuses.push(CliToolStatus {
            name: tool.name.to_owned(),
            path,
            version: shim_version,
            version_state,
            auth_state: CliProbeState::NotChecked,
        });
        if let (Some(Executable::Native(path)), Some(cwd)) = (executable, cwd.clone()) {
            tasks.spawn(async move {
                let version = timeout(PROBE_TIMEOUT, probe_version(tool, &path, &cwd))
                    .await
                    .ok()
                    .flatten();
                (index, version)
            });
        }
    }

    while let Some(result) = tasks.join_next().await {
        if let Ok((index, version)) = result {
            statuses[index].version_state = if version.is_some() {
                CliProbeState::Available
            } else {
                CliProbeState::Failed
            };
            statuses[index].version = version;
        }
    }
    statuses
}

fn discover(tool: Tool, search_path: &OsString) -> Option<Executable> {
    let native = if cfg!(windows) {
        format!("{}.exe", tool.name)
    } else {
        tool.name.to_owned()
    };
    let shim_extensions = if cfg!(windows) && tool.npm_package.is_some() {
        ["cmd", "ps1"].as_slice()
    } else {
        [].as_slice()
    };

    env::split_paths(search_path)
        .filter(|dir| dir.is_absolute())
        .find_map(|dir| {
            let path = dir.join(&native);
            if path.is_file() {
                return Some(Executable::Native(path));
            }
            shim_extensions.iter().find_map(|extension| {
                let path = dir.join(format!("{}.{extension}", tool.name));
                path.is_file().then_some(Executable::Shim(path))
            })
        })
}

async fn npm_manifest_version(tool: Tool, shim: &Path) -> Option<String> {
    let package = tool.npm_package?;
    let manifest = shim
        .parent()?
        .join("node_modules")
        .join(package)
        .join("package.json");
    let executable_dir = shim.parent()?.canonicalize().ok()?;
    let manifest = tokio::fs::canonicalize(manifest).await.ok()?;
    if !manifest.starts_with(executable_dir)
        || !tokio::fs::metadata(&manifest).await.ok()?.is_file()
    {
        return None;
    }
    let file = tokio::fs::File::open(manifest).await.ok()?;
    let mut bytes = Vec::new();
    file.take(64 * 1024).read_to_end(&mut bytes).await.ok()?;
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    if parsed.get("name")?.as_str()? != package {
        return None;
    }
    numeric_version(parsed.get("version")?.as_str()?)
}

async fn probe_version(tool: Tool, path: &Path, cwd: &Path) -> Option<String> {
    let mut command = Command::new(path);
    command
        .current_dir(cwd)
        .args(tool.args)
        .env_clear()
        .env("CHECKPOINT_DISABLE", "1")
        .env("DO_NOT_TRACK", "1")
        .env("VERCEL_TELEMETRY_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for key in [
        "SystemRoot",
        "WINDIR",
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TMP",
        "TEMP",
    ] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let stderr = child.stderr.take()?;
    let (stdout, stderr) = tokio::try_join!(read_bounded(stdout), read_bounded(stderr)).ok()?;
    if !child.wait().await.ok()?.success() {
        return None;
    }
    extract_version(tool.name, &stdout).or_else(|| extract_version(tool.name, &stderr))
}

async fn read_bounded(reader: impl AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(OUTPUT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 > OUTPUT_LIMIT {
        return Err(std::io::Error::other(
            "Tool version output exceeded its limit",
        ));
    }
    Ok(bytes)
}

fn extract_version(tool: &str, data: &[u8]) -> Option<String> {
    if tool == "terraform" {
        let value: serde_json::Value = serde_json::from_slice(data).ok()?;
        return numeric_version(value.get("terraform_version")?.as_str()?);
    }
    std::str::from_utf8(data)
        .ok()?
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '.'))
        .find_map(numeric_version)
}

fn numeric_version(text: &str) -> Option<String> {
    let mut parts = text.trim_start_matches('v').split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    let patch = parts.next()?;
    if [major, minor, patch]
        .iter()
        .any(|part| part.is_empty() || part.len() > 9 || !part.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(format!("{major}.{minor}.{patch}"))
}

#[cfg(test)]
mod tests {
    use super::{Executable, TOOLS, discover, extract_version, npm_manifest_version};

    #[test]
    fn extracts_only_known_version_fields() {
        assert_eq!(
            extract_version("git", b"git version 2.54.0.windows.1").as_deref(),
            Some("2.54.0")
        );
        assert_eq!(
            extract_version(
                "terraform",
                br#"{"terraform_version":"1.17.0","other":"private"}"#,
            )
            .as_deref(),
            Some("1.17.0")
        );
        assert_eq!(extract_version("terraform", b"secret 9.0.0"), None);
    }

    #[tokio::test]
    async fn reads_npm_version_metadata_without_execing_the_shim() {
        let prefix = tempfile::tempdir().unwrap();
        let shim = prefix.path().join("vercel.cmd");
        let package = prefix.path().join("node_modules/vercel");
        std::fs::write(&shim, "not even a valid command").unwrap();
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"vercel","version":"67.0.0"}"#,
        )
        .unwrap();
        let paths = std::env::join_paths([prefix.path()]).unwrap();
        if cfg!(windows) {
            assert!(matches!(
                discover(TOOLS[2], &paths),
                Some(Executable::Shim(path)) if path == shim
            ));
        }
        assert_eq!(
            npm_manifest_version(TOOLS[2], &shim).await.as_deref(),
            Some("67.0.0")
        );
    }
}
