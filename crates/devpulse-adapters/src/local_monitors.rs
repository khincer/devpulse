use std::{
    collections::HashSet,
    fs::{self, Metadata},
    io::{ErrorKind, Read},
    net::{Ipv4Addr, Ipv6Addr},
    path::Path,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use chrono::Utc;
use devpulse_core::{
    CoreError, MONITOR_BATCH_LIMIT, MonitorKind, MonitorProbe, MonitorRecord, MonitorStatus,
    Project,
};
use futures_util::future::join_all;
use reqwest::{Client, Url};
use serde::Deserialize;
use tokio::{task::spawn_blocking, time::timeout};
use zeroize::Zeroizing;

use crate::environment::open_local_file;

#[path = "local_monitors_platform.rs"]
mod platform;

const MANIFEST_LIMIT: u64 = 16 * 1024;
const CHECK_TIMEOUT: Duration = Duration::from_secs(2);
const INVALID_CONFIG: CoreError = CoreError::InvalidMonitorConfig;

pub struct LocalMonitorProbe;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    checks: Vec<Check>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Check {
    Http { name: String, url: String },
    Process { name: String, executable: String },
}

enum Target {
    Http(Url),
    Process(String),
}

#[async_trait]
impl MonitorProbe for LocalMonitorProbe {
    async fn check(&self, project: &Project) -> Result<Vec<MonitorRecord>, CoreError> {
        let root = project.root_path.clone();
        let targets = timeout(CHECK_TIMEOUT, spawn_blocking(move || targets(&root)))
            .await
            .map_err(|_| INVALID_CONFIG)?
            .map_err(|_| INVALID_CONFIG)??;

        let http = targets
            .iter()
            .any(|(_, target)| matches!(target, Target::Http(_)))
            .then(http_client)
            .flatten();
        let snapshot = async {
            if !targets
                .iter()
                .any(|(_, target)| matches!(target, Target::Process(_)))
            {
                return None;
            }
            timeout(CHECK_TIMEOUT, spawn_blocking(platform::running_executables))
                .await
                .ok()?
                .ok()?
        };
        let client = http.as_ref();
        let request = join_all(targets.iter().map(|(_, target)| async move {
            match (target, client) {
                (Target::Http(url), Some(client)) => http_observation(client, url).await,
                _ => None,
            }
        }));
        let (processes, observations) = tokio::join!(snapshot, request);
        let checked_at = Utc::now();

        Ok(targets
            .into_iter()
            .zip(observations)
            .map(|((name, target), http)| {
                let (kind, status, http_status, latency_ms) = match target {
                    Target::Http(_) => {
                        let (status, code, latency) = match http {
                            Some((code @ 200..=299, latency)) => {
                                (MonitorStatus::Healthy, Some(code), Some(latency))
                            }
                            Some((code, latency)) => {
                                (MonitorStatus::Unhealthy, Some(code), Some(latency))
                            }
                            None => (MonitorStatus::Unavailable, None, None),
                        };
                        (MonitorKind::Http, status, code, latency)
                    }
                    Target::Process(name) => {
                        let status = match &processes {
                            Some(names) if names.contains(&name) => MonitorStatus::Healthy,
                            Some(_) => MonitorStatus::Unhealthy,
                            None => MonitorStatus::Unavailable,
                        };
                        (MonitorKind::Process, status, None, None)
                    }
                };
                MonitorRecord {
                    name,
                    kind,
                    status,
                    checked_at,
                    http_status,
                    latency_ms,
                }
            })
            .collect())
    }
}

fn targets(root: &Path) -> Result<Vec<(String, Target)>, CoreError> {
    let Some(bytes) = read_manifest(root)? else {
        return Ok(Vec::new());
    };
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| INVALID_CONFIG)?;
    if manifest.checks.len() > MONITOR_BATCH_LIMIT {
        return Err(INVALID_CONFIG);
    }
    let checks: Vec<_> = manifest
        .checks
        .into_iter()
        .map(|check| match check {
            Check::Http { name, url } => Ok((name, Target::Http(loopback_url(&url)?))),
            Check::Process { name, executable } if valid_executable(&executable) => {
                Ok((name, Target::Process(executable.to_ascii_lowercase())))
            }
            Check::Process { .. } => Err(INVALID_CONFIG),
        })
        .collect::<Result<_, _>>()?;
    let mut names = HashSet::new();
    if checks
        .iter()
        .any(|(name, _)| !MonitorRecord::valid_name(name) || !names.insert(name))
    {
        return Err(INVALID_CONFIG);
    }
    Ok(checks)
}

fn read_manifest(root: &Path) -> Result<Option<Zeroizing<Vec<u8>>>, CoreError> {
    if !root.is_absolute() || fs::canonicalize(root).ok().as_deref() != Some(root) {
        return Err(INVALID_CONFIG);
    }
    let directory = root.join(".devpulse");
    let Some(metadata) = optional_metadata(&directory)? else {
        return Ok(None);
    };
    if !metadata.is_dir() || platform::is_link(&metadata) {
        return Err(INVALID_CONFIG);
    }
    let path = directory.join("monitors.json");
    let Some(metadata) = optional_metadata(&path)? else {
        return Ok(None);
    };
    if !metadata.is_file() || platform::is_link(&metadata) || metadata.len() > MANIFEST_LIMIT {
        return Err(INVALID_CONFIG);
    }

    let file = open_local_file(&path).ok_or(INVALID_CONFIG)?;

    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MANIFEST_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID_CONFIG)?;
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err(INVALID_CONFIG);
    }
    Ok(Some(bytes))
}

fn optional_metadata(path: &Path) -> Result<Option<Metadata>, CoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(INVALID_CONFIG),
    }
}

fn loopback_url(raw: &str) -> Result<Url, CoreError> {
    if raw.len() > 2048
        || raw
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
        || raw.contains(['\\', '?', '#'])
    {
        return Err(INVALID_CONFIG);
    }
    let authority = raw
        .strip_prefix("http://")
        .ok_or(INVALID_CONFIG)?
        .split('/')
        .next()
        .ok_or(INVALID_CONFIG)?;
    // URL parsers normalize some non-literal hosts; validate the wire authority first.
    let (loopback, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (ip, port) = bracketed.split_once(']').ok_or(INVALID_CONFIG)?;
        (
            ip.parse::<Ipv6Addr>().is_ok_and(|ip| ip.is_loopback()),
            port,
        )
    } else {
        let (ip, port) = authority.split_at(authority.find(':').unwrap_or(authority.len()));
        (
            ip.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback()),
            port,
        )
    };
    if !loopback || (!port.is_empty() && !port.strip_prefix(':').is_some_and(valid_port)) {
        return Err(INVALID_CONFIG);
    }
    Url::parse(raw).map_err(|_| INVALID_CONFIG)
}

fn valid_port(port: &str) -> bool {
    !port.is_empty()
        && port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|number| number != 0)
}

fn valid_executable(name: &str) -> bool {
    name.len() <= 255
        && name.trim() == name
        && name
            .get(name.len().saturating_sub(4)..)
            .is_some_and(|suffix| name.len() > 4 && suffix.eq_ignore_ascii_case(".exe"))
        && name
            .bytes()
            .all(|byte| matches!(byte, b' '..=b'~') && !b"<>:\"/\\|?*".contains(&byte))
}

fn http_client() -> Option<Client> {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .http1_only()
        .pool_max_idle_per_host(0)
        .timeout(CHECK_TIMEOUT)
        .build()
        .ok()
}

async fn http_observation(client: &Client, url: &Url) -> Option<(u16, u32)> {
    let started = Instant::now();
    let code = client.get(url.clone()).send().await.ok()?.status().as_u16();
    (100..=599).contains(&code).then(|| {
        let millis = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        (code, millis)
    })
}
