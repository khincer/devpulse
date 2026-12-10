use std::{env, path::Path, time::Duration};

use chrono::{DateTime, Utc};
use devpulse_core::{DeployProvider, DeploymentRecord, ProviderError};
use serde::Deserialize;
use tokio::{process::Command, task::JoinSet, time::timeout};
use zeroize::Zeroizing;

use crate::deployment_cli::{neutral_cwd, resolve_tool, run};

const RUN_LIMIT: &str = "20";
const DEPLOYMENT_LIMIT: u32 = 10;
const GITHUB_TIMEOUT: Duration = Duration::from_secs(25);
const ORIGIN_TIMEOUT: Duration = Duration::from_secs(4);
const STATUS_BUDGET: Duration = Duration::from_secs(4);

pub(crate) async fn fetch(root: &Path) -> Result<Vec<DeploymentRecord>, ProviderError> {
    timeout(GITHUB_TIMEOUT, fetch_feed(root))
        .await
        .map_err(|_| ProviderError::TimedOut)?
}

async fn fetch_feed(root: &Path) -> Result<Vec<DeploymentRecord>, ProviderError> {
    let slug = timeout(ORIGIN_TIMEOUT, read_origin(root))
        .await
        .map_err(|_| ProviderError::TimedOut)??;
    let cwd = neutral_cwd()?;
    let mut actions = github_command()?;
    actions
        .args(["run", "list", "--repo"])
        .arg(format!("github.com/{slug}"))
        .args([
            "--limit",
            RUN_LIMIT,
            "--json",
            "databaseId,workflowName,status,conclusion,createdAt,headSha",
        ]);
    let deployments = github_api(&format!(
        "repos/{slug}/deployments?per_page={DEPLOYMENT_LIMIT}"
    ))?;
    let (actions_json, deployments_json) =
        tokio::try_join!(run(actions, &cwd), run(deployments, &cwd))?;
    let mut records = parse_workflow_runs(&Zeroizing::new(actions_json), &slug)?;
    let mut deployments = parse_deployments(&Zeroizing::new(deployments_json))?;

    let mut statuses = JoinSet::new();
    for (index, record) in deployments.iter().enumerate() {
        let id = record
            .external_id
            .strip_prefix("deployment:")
            .ok_or(ProviderError::InvalidResponse)?;
        let command = github_api(&format!(
            "repos/{slug}/deployments/{id}/statuses?per_page=1"
        ))?;
        let cwd = cwd.clone();
        statuses.spawn(async move { (index, run(command, &cwd).await) });
    }
    let _ = timeout(STATUS_BUDGET, async {
        while let Some(result) = statuses.join_next().await {
            if let Ok((index, Ok(bytes))) = result {
                apply_status(&mut deployments[index], &Zeroizing::new(bytes));
            }
        }
    })
    .await;
    records.append(&mut deployments);
    Ok(records)
}

pub(crate) fn github_command() -> Result<Command, ProviderError> {
    let mut command = resolve_tool("gh")?;
    command.env_remove("GH_HOST").env_remove("GH_REPO");
    Ok(command)
}

pub(crate) fn github_api(endpoint: &str) -> Result<Command, ProviderError> {
    let mut command = github_command()?;
    command
        .args([
            "api",
            "--hostname",
            "github.com",
            "--method",
            "GET",
            "--header",
            "Accept: application/vnd.github+json",
        ])
        .arg(endpoint);
    Ok(command)
}

pub(crate) async fn read_origin(root: &Path) -> Result<String, ProviderError> {
    if !tokio::fs::metadata(root.join(".git"))
        .await
        .is_ok_and(|entry| entry.is_file() || entry.is_dir())
    {
        return Err(ProviderError::NotConfigured);
    }

    let mut git = resolve_tool("git")?;
    git.args([
        "--no-optional-locks",
        "--git-dir=.git",
        "--work-tree=.",
        "config",
        "--local",
        "--no-includes",
        "--null",
        "--get-all",
        "remote.origin.url",
    ]);
    for (key, _) in env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            git.env_remove(key);
        }
    }
    let output = Zeroizing::new(run(git, root).await.map_err(|error| {
        if matches!(error, ProviderError::RequestFailed) {
            ProviderError::NotConfigured
        } else {
            error
        }
    })?);
    std::str::from_utf8(&output)
        .ok()
        .and_then(|output| output.strip_suffix('\0'))
        .and_then(parse_github_origin)
        .ok_or(ProviderError::NotConfigured)
}

fn parse_github_origin(origin: &str) -> Option<String> {
    let (host, path) = if let Some(rest) = origin.strip_prefix("https://") {
        rest.split_once('/')?
    } else if let Some(rest) = origin.strip_prefix("ssh://git@") {
        rest.split_once('/')?
    } else {
        origin.strip_prefix("git@")?.split_once(':')?
    };
    if !host.eq_ignore_ascii_case("github.com") {
        return None;
    }

    let path = path.strip_suffix('/').unwrap_or(path);
    let (owner, repository) = path.split_once('/')?;
    let repository = repository.strip_suffix(".git").unwrap_or(repository);
    if owner.is_empty()
        || owner.len() > 39
        || !owner
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || owner.starts_with('-')
        || owner.ends_with('-')
        || repository.is_empty()
        || repository.len() > 100
        || matches!(repository, "." | "..")
        || !repository
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some(format!("{owner}/{repository}"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowRun {
    database_id: u64,
    workflow_name: Option<String>,
    status: String,
    conclusion: Option<String>,
    created_at: DateTime<Utc>,
    head_sha: Option<String>,
}

fn parse_workflow_runs(
    bytes: &[u8],
    repository: &str,
) -> Result<Vec<DeploymentRecord>, ProviderError> {
    let runs: Vec<WorkflowRun> =
        serde_json::from_slice(bytes).map_err(|_| ProviderError::InvalidResponse)?;
    runs.into_iter()
        .map(|item| {
            if item.database_id == 0 {
                return Err(ProviderError::InvalidResponse);
            }
            let conclusion = item
                .conclusion
                .as_deref()
                .and_then(known_state)
                .filter(|_| item.status == "completed");
            let state = conclusion.or_else(|| known_state(&item.status));
            Ok(DeploymentRecord {
                provider: DeployProvider::Gh,
                external_id: format!("run:{}", item.database_id),
                title: item
                    .workflow_name
                    .as_deref()
                    .and_then(short_text)
                    .unwrap_or_else(|| "GitHub Actions run".to_owned()),
                state: state.unwrap_or("unknown").to_owned(),
                occurred_at: item.created_at,
                environment: None,
                revision: item.head_sha.filter(|value| is_revision(value)),
                url: Some(format!(
                    "https://github.com/{repository}/actions/runs/{}",
                    item.database_id
                )),
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct Deployment {
    id: u64,
    environment: Option<String>,
    sha: Option<String>,
    created_at: DateTime<Utc>,
}

fn parse_deployments(bytes: &[u8]) -> Result<Vec<DeploymentRecord>, ProviderError> {
    let items: Vec<Deployment> =
        serde_json::from_slice(bytes).map_err(|_| ProviderError::InvalidResponse)?;
    items
        .into_iter()
        .take(DEPLOYMENT_LIMIT as usize)
        .map(|item| {
            if item.id == 0 {
                return Err(ProviderError::InvalidResponse);
            }
            Ok(DeploymentRecord {
                provider: DeployProvider::Gh,
                external_id: format!("deployment:{}", item.id),
                title: "Deployment".to_owned(),
                state: "unknown".to_owned(),
                occurred_at: item.created_at,
                environment: item.environment.as_deref().and_then(short_text),
                revision: item.sha.filter(|value| is_revision(value)),
                url: None,
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct DeploymentStatus {
    state: String,
}

fn apply_status(record: &mut DeploymentRecord, bytes: &[u8]) {
    if let Ok(statuses) = serde_json::from_slice::<Vec<DeploymentStatus>>(bytes)
        && let Some(state) = statuses.first().and_then(|item| known_state(&item.state))
    {
        record.state = state.to_owned();
    }
}

fn known_state(value: &str) -> Option<&str> {
    matches!(
        value,
        "action_required"
            | "cancelled"
            | "completed"
            | "error"
            | "failure"
            | "in_progress"
            | "inactive"
            | "neutral"
            | "pending"
            | "queued"
            | "requested"
            | "skipped"
            | "stale"
            | "startup_failure"
            | "success"
            | "timed_out"
            | "waiting"
    )
    .then_some(value)
}

fn short_text(value: &str) -> Option<String> {
    let safe = value
        .chars()
        .filter(|character| !character.is_control())
        .take(120)
        .collect::<String>();
    let clean = safe.trim();
    (!clean.is_empty()).then(|| clean.to_owned())
}

fn is_revision(value: &str) -> bool {
    !value.is_empty() && value.len() <= 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
#[path = "deployment_github_tests.rs"]
mod tests;
