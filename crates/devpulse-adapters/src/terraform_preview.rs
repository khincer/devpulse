use std::path::Path;

use async_trait::async_trait;
use devpulse_core::{Project, TerraformOutcome, TerraformPlanner, TerraformPreview};

#[cfg(any(windows, test))]
use devpulse_core::TerraformCounts;
#[cfg(any(windows, test))]
use serde::{Deserialize, de::IgnoredAny};
#[cfg(any(windows, test))]
use std::{
    fs,
    io::{ErrorKind, Read},
};
#[cfg(any(windows, test))]
use zeroize::Zeroizing;

#[cfg(windows)]
#[path = "terraform_preview_windows.rs"]
mod windows;

#[cfg(any(windows, test))]
const BACKEND_LIMIT: u64 = 1024 * 1024;

pub struct LocalTerraformPlanner;

#[async_trait]
impl TerraformPlanner for LocalTerraformPlanner {
    async fn preview(&self, project: &Project, directory: &Path) -> TerraformPreview {
        #[cfg(windows)]
        {
            use std::{
                sync::{
                    Arc,
                    atomic::{AtomicBool, Ordering},
                },
                time::{Duration, Instant},
            };
            struct CancelOnDrop(Arc<AtomicBool>);
            impl Drop for CancelOnDrop {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            const PREVIEW_LIMIT: Duration = Duration::from_secs(60);
            let deadline = Instant::now() + PREVIEW_LIMIT;
            let root = project.root_path.clone();
            let directory = directory.to_owned();
            let cancelled = CancelOnDrop(Arc::new(AtomicBool::new(false)));
            let worker_cancelled = Arc::clone(&cancelled.0);
            tokio::time::timeout(
                PREVIEW_LIMIT,
                tokio::task::spawn_blocking(move || {
                    windows::preview(&root, &directory, deadline, &worker_cancelled)
                }),
            )
            .await
            .map_or_else(
                |_| without_counts(TerraformOutcome::TimedOut),
                |result| result.unwrap_or_else(|_| without_counts(TerraformOutcome::Failed)),
            )
        }
        #[cfg(not(windows))]
        {
            let _ = (project, directory);
            without_counts(TerraformOutcome::CliUnavailable)
        }
    }
}

fn without_counts(outcome: TerraformOutcome) -> TerraformPreview {
    TerraformPreview {
        outcome,
        counts: None,
    }
}

#[cfg(any(windows, test))]
fn inherit_key(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    !matches!(
        key.as_str(),
        "TF_CLI_ARGS"
            | "TF_REATTACH_PROVIDERS"
            | "TF_WORKSPACE"
            | "TF_DATA_DIR"
            | "TF_IN_AUTOMATION"
            | "TF_INPUT"
            | "CHECKPOINT_DISABLE"
    ) && !["TF_CLI_ARGS_", "TF_LOG", "TF_CLOUD_"]
        .iter()
        .any(|prefix| key.starts_with(prefix))
}

#[cfg(any(windows, test))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackendState {
    version: u32,
    backend: Option<BackendKind>,
    state_store: Option<IgnoredAny>,
    remote: Option<IgnoredAny>,
    #[serde(rename = "terraform_version")]
    _terraform_version: Option<IgnoredAny>,
    #[serde(rename = "serial")]
    _serial: Option<IgnoredAny>,
    #[serde(rename = "lineage")]
    _lineage: Option<IgnoredAny>,
}

#[cfg(any(windows, test))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackendKind {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "config")]
    _config: Option<IgnoredAny>,
    #[serde(rename = "hash")]
    _hash: Option<IgnoredAny>,
}

#[cfg(any(windows, test))]
fn supported_backend(root: &Path) -> bool {
    read_backend(root).unwrap_or(false)
}

#[cfg(any(windows, test))]
fn read_backend(root: &Path) -> Option<bool> {
    let directory = root.join(".terraform");
    match fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.is_dir() && fs::canonicalize(&directory).ok()? == directory => (),
        Err(error) if error.kind() == ErrorKind::NotFound => return Some(true),
        _ => return None,
    }
    let path = directory.join("terraform.tfstate");
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= BACKEND_LIMIT => (),
        Err(error) if error.kind() == ErrorKind::NotFound => return Some(true),
        _ => return None,
    }
    let file = crate::environment::open_local_file(&path)?;
    let mut bytes = Zeroizing::new(vec![0_u8; BACKEND_LIMIT as usize + 1]);
    let mut len = 0;
    let mut file = file.take(BACKEND_LIMIT + 1);
    while len < bytes.len() {
        let read = file.read(&mut bytes[len..]).ok()?;
        if read == 0 {
            break;
        }
        len += read;
    }
    if len as u64 > BACKEND_LIMIT {
        return None;
    }
    let state = serde_json::from_slice::<BackendState>(&bytes[..len]).ok()?;
    Some(
        state.version == 3
            && state.remote.is_none()
            && state.state_store.is_none()
            && state.backend.is_none_or(|backend| {
                matches!(
                    backend.kind.as_str(),
                    "local"
                        | "azurerm"
                        | "consul"
                        | "cos"
                        | "gcs"
                        | "http"
                        | "inmem"
                        | "kubernetes"
                        | "oci"
                        | "oss"
                        | "pg"
                        | "s3"
                )
            }),
    )
}

#[cfg(any(windows, test))]
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum UiEvent {
    Version {
        ui: String,
    },
    ChangeSummary {
        changes: UiCounts,
    },
    #[serde(other)]
    Other,
}

#[cfg(any(windows, test))]
#[derive(Deserialize)]
struct UiCounts {
    operation: String,
    add: u32,
    change: u32,
    remove: u32,
    #[serde(default)]
    import: u32,
}

#[cfg(any(windows, test))]
fn summarize(code: u32, output: &[u8]) -> TerraformPreview {
    let outcome = match code {
        0 => TerraformOutcome::NoChanges,
        2 => TerraformOutcome::Changes,
        _ => return without_counts(TerraformOutcome::Failed),
    };
    let Some(counts) = parse_summary(output) else {
        return without_counts(TerraformOutcome::InvalidOutput);
    };
    if code == 0 && [counts.add, counts.change, counts.remove, counts.import] != [0; 4] {
        return without_counts(TerraformOutcome::InvalidOutput);
    }
    TerraformPreview {
        outcome,
        counts: Some(counts),
    }
}

#[cfg(any(windows, test))]
fn parse_summary(output: &[u8]) -> Option<TerraformCounts> {
    let mut events = output
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
        .map(serde_json::from_slice::<UiEvent>);
    let UiEvent::Version { ui } = events.next()?.ok()? else {
        return None;
    };
    ui.strip_prefix("1.")?.parse::<u32>().ok()?;
    let mut counts = None;
    for event in events {
        match event.ok()? {
            UiEvent::ChangeSummary { changes }
                if counts.is_none() && changes.operation == "plan" =>
            {
                counts = Some(TerraformCounts {
                    add: changes.add,
                    change: changes.change,
                    remove: changes.remove,
                    import: changes.import,
                });
            }
            UiEvent::Other => (),
            _ => return None,
        }
    }
    counts
}

#[cfg(test)]
#[path = "terraform_preview_tests.rs"]
mod tests;
