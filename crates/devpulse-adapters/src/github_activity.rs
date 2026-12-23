use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use chrono::{DateTime, Utc};
use devpulse_core::{
    ACTIVITY_MANIFEST_MAX_BYTES, ActionsJob, ActionsRunDetail, ActionsRunRef, ActionsStep,
    ActivityManifest, ActivitySnapshot, ActivityStatus, Project, ProviderError, RunEvidence,
    classify_activity, waiting,
};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::time::timeout;
use zeroize::Zeroizing;

use crate::{
    deployment_cli::{neutral_cwd, run},
    deployment_github::{github_api, read_origin},
    environment::open_local_file,
};

type Result<T> = std::result::Result<T, ProviderError>;
// Poll waiting states first so a run starting mid-sweep can still appear in in_progress.
const ACTIVE_STATES: [&str; 5] = ["queued", "requested", "pending", "waiting", "in_progress"];
const MAX_GETS: u8 = 12;
const PAGE_SIZE: usize = 100;
const DEADLINE: Duration = Duration::from_secs(25);

pub async fn get_project_activity(
    project: &Project,
    can_read: &(dyn Fn() -> bool + Sync),
) -> Result<ActivitySnapshot> {
    timeout(DEADLINE, load_activity(project, can_read))
        .await
        .map_err(|_| ProviderError::TimedOut)?
}

async fn load_activity(
    project: &Project,
    can_read: &(dyn Fn() -> bool + Sync),
) -> Result<ActivitySnapshot> {
    let (manifest, mut api) = project_context(project, can_read).await?;
    let mut listings = observe_active_runs(&manifest, &mut api).await?;

    // Inspect newest runs first so tighter budgets are spent on likelier selections.
    listings.sort_unstable_by_key(|item| {
        std::cmp::Reverse((item.run_started_at.unwrap_or(item.created_at), item.id))
    });
    let mut evidence = Vec::with_capacity(listings.len());
    for item in listings {
        let rule = manifest
            .rule(item.workflow_id, &item.event)
            .ok_or(ProviderError::InvalidResponse)?;
        let mut run = item.to_evidence(None)?;
        if run.status == "in_progress" && rule.rollout_job().is_some() {
            run.jobs = api.jobs(item.id, run.run.attempt).await.ok();
        }
        evidence.push(run);
    }

    let status = classify_activity(&manifest.rules, &evidence);
    if status == ActivityStatus::Unavailable {
        return Err(ProviderError::InvalidResponse);
    }
    Ok(ActivitySnapshot {
        status,
        checked_at: Utc::now(),
    })
}

async fn observe_active_runs(
    manifest: &ActivityManifest,
    feed: &mut impl ActiveRunFeed,
) -> Result<Vec<GitHubRun>> {
    for _ in 0..2 {
        let mut relevant = HashMap::<u64, GitHubRun>::new();
        for status in ACTIVE_STATES {
            let mut seen = HashSet::new();
            for item in feed.active_runs(status).await? {
                if item.id == 0 || !seen.insert(item.id) || item.status != status {
                    return Err(ProviderError::InvalidResponse);
                }
                if manifest.rule(item.workflow_id, &item.event).is_none() {
                    continue;
                }
                if let Some(previous) = relevant.get(&item.id) {
                    if previous.workflow_id != item.workflow_id || previous.event != item.event {
                        return Err(ProviderError::InvalidResponse);
                    }
                    let (Some(prior), Some(current)) = (previous.run_attempt, item.run_attempt)
                    else {
                        return Err(ProviderError::InvalidResponse);
                    };
                    if prior > current {
                        continue;
                    }
                }
                relevant.insert(item.id, item);
            }
        }
        if !relevant.is_empty() {
            return Ok(relevant.into_values().collect());
        }
    }
    Ok(vec![])
}
pub async fn get_actions_run_detail(
    project: &Project,
    run_id: &str,
    attempt: u32,
    can_read: &(dyn Fn() -> bool + Sync),
) -> Result<ActionsRunDetail> {
    let id = run_id
        .parse::<u64>()
        .ok()
        .filter(|id| *id > 0 && id.to_string() == run_id)
        .filter(|_| attempt > 0)
        .ok_or(ProviderError::InvalidResponse)?;
    timeout(DEADLINE, async {
        let (manifest, mut api) = project_context(project, can_read).await?;
        let item: GitHubRun = api
            .get(&format!(
                "repos/{}/actions/runs/{id}/attempts/{attempt}",
                api.slug
            ))
            .await?;
        if item.id != id || manifest.rule(item.workflow_id, &item.event).is_none() {
            return Err(ProviderError::InvalidResponse);
        }
        let run = item.to_evidence(Some(attempt))?.run;
        let jobs = api.jobs(id, attempt).await?;
        Ok(ActionsRunDetail { run, jobs })
    })
    .await
    .map_err(|_| ProviderError::TimedOut)?
}

async fn project_context<'a>(
    project: &Project,
    can_read: &'a (dyn Fn() -> bool + Sync),
) -> Result<(ActivityManifest, GitHub<'a>)> {
    if !project.trusted {
        return Err(ProviderError::NotConfigured);
    }
    let root = project.root_path.clone();
    let manifest = tokio::task::spawn_blocking(move || read_manifest(&root))
        .await
        .map_err(|_| ProviderError::InvalidResponse)??;
    let slug = timeout(Duration::from_secs(4), read_origin(&project.root_path))
        .await
        .map_err(|_| ProviderError::TimedOut)??;
    Ok((
        manifest,
        GitHub {
            slug,
            cwd: neutral_cwd()?,
            calls_left: MAX_GETS,
            can_read,
        },
    ))
}

fn read_manifest(root: &Path) -> Result<ActivityManifest> {
    // A missing folder is a failed read, not a project without a manifest.
    let root = root
        .canonicalize()
        .map_err(|_| ProviderError::InvalidResponse)?;
    let directory = root.join(".devpulse");
    let metadata = fs::symlink_metadata(&directory).map_err(manifest_error)?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || directory.canonicalize().ok().as_ref() != Some(&directory)
    {
        return Err(ProviderError::InvalidResponse);
    }
    let path = directory.join("activity.json");
    let metadata = fs::symlink_metadata(&path).map_err(manifest_error)?;
    if !metadata.is_file() || metadata.len() > ACTIVITY_MANIFEST_MAX_BYTES as u64 {
        return Err(ProviderError::InvalidResponse);
    }
    let file = open_local_file(&path).ok_or(ProviderError::InvalidResponse)?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take((ACTIVITY_MANIFEST_MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(manifest_error)?;
    ActivityManifest::parse(&bytes)
}

fn manifest_error(error: std::io::Error) -> ProviderError {
    if error.kind() == ErrorKind::NotFound {
        ProviderError::NotConfigured
    } else {
        ProviderError::InvalidResponse
    }
}

struct GitHub<'a> {
    slug: String,
    cwd: PathBuf,
    calls_left: u8,
    can_read: &'a (dyn Fn() -> bool + Sync),
}

#[async_trait::async_trait]
trait ActiveRunFeed: Send {
    async fn active_runs(&mut self, status: &'static str) -> Result<Vec<GitHubRun>>;
}

#[async_trait::async_trait]
impl ActiveRunFeed for GitHub<'_> {
    async fn active_runs(&mut self, status: &'static str) -> Result<Vec<GitHubRun>> {
        let endpoint = format!("repos/{}/actions/runs?status={status}", self.slug);
        self.counted_pages(&endpoint, |page: RunsPage| {
            (page.total_count, page.workflow_runs)
        })
        .await
    }
}

impl GitHub<'_> {
    async fn get<T: DeserializeOwned>(&mut self, endpoint: &str) -> Result<T> {
        if !(self.can_read)() {
            return Err(ProviderError::RequestFailed);
        }
        self.calls_left = self
            .calls_left
            .checked_sub(1)
            .ok_or(ProviderError::TimedOut)?;
        let bytes = Zeroizing::new(run(github_api(endpoint)?, &self.cwd).await?);
        serde_json::from_slice(&bytes).map_err(|_| ProviderError::InvalidResponse)
    }

    async fn counted_pages<Response: DeserializeOwned, Item>(
        &mut self,
        endpoint: &str,
        unpack: impl Fn(Response) -> (usize, Vec<Item>),
    ) -> Result<Vec<Item>> {
        let mut state = PageState::default();
        let mut result = Vec::new();
        let separator = if endpoint.contains('?') { '&' } else { '?' };
        loop {
            let (total, mut entries) = unpack(
                self.get(&format!(
                    "{endpoint}{separator}per_page={PAGE_SIZE}&page={}",
                    state.page
                ))
                .await?,
            );
            let next = state.next(entries.len(), total)?;
            state.advance(entries.len(), total);
            result.append(&mut entries);
            if next.is_none() {
                return Ok(result);
            }
        }
    }

    async fn jobs(&mut self, run_id: u64, attempt: u32) -> Result<Vec<ActionsJob>> {
        let mut ids = HashSet::new();
        self.counted_pages(
            &format!(
                "repos/{}/actions/runs/{run_id}/attempts/{attempt}/jobs",
                self.slug
            ),
            |page: JobsPage| (page.total_count, page.jobs),
        )
        .await?
        .into_iter()
        .map(|item| {
            if !ids.insert(item.id) {
                return Err(ProviderError::InvalidResponse);
            }
            item.into_job(run_id, attempt)
        })
        .collect()
    }
}

struct PageState {
    seen: usize,
    page: usize,
    total: Option<usize>,
}

impl Default for PageState {
    fn default() -> Self {
        Self {
            seen: 0,
            page: 1,
            total: None,
        }
    }
}

impl PageState {
    fn next(&self, count: usize, total: usize) -> Result<Option<usize>> {
        let seen = self.seen + count;
        if count > PAGE_SIZE
            || seen > total
            || self.total.is_some_and(|previous| previous != total)
            || (count < PAGE_SIZE && seen != total)
            || (self.page > 1 && count == 0)
        {
            return Err(ProviderError::InvalidResponse);
        }
        Ok((seen < total).then_some(self.page + 1))
    }

    fn advance(&mut self, count: usize, total: usize) {
        self.seen += count;
        self.page += 1;
        self.total = Some(total);
    }
}

#[derive(Deserialize)]
struct RunsPage {
    total_count: usize,
    workflow_runs: Vec<GitHubRun>,
}

#[derive(Deserialize)]
struct GitHubRun {
    id: u64,
    workflow_id: u64,
    run_attempt: Option<u32>,
    name: Option<String>,
    event: String,
    head_branch: Option<String>,
    status: String,
    created_at: DateTime<Utc>,
    run_started_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pull_requests: Vec<PullRequest>,
}

#[derive(Deserialize)]
struct PullRequest {
    number: u32,
}

impl GitHubRun {
    fn to_evidence(&self, expected_attempt: Option<u32>) -> Result<RunEvidence> {
        if self
            .run_attempt
            .zip(expected_attempt)
            .is_some_and(|(actual, expected)| actual != expected)
        {
            return Err(ProviderError::InvalidResponse);
        }
        let attempt = self
            .run_attempt
            .or(expected_attempt)
            .filter(|attempt| *attempt > 0)
            .ok_or(ProviderError::InvalidResponse)?;
        if self.id == 0
            || self.workflow_id == 0
            || !(waiting(&self.status)
                || matches!(self.status.as_str(), "in_progress" | "completed"))
        {
            return Err(ProviderError::InvalidResponse);
        }
        let pr_number = match (self.event.as_str(), self.pull_requests.as_slice()) {
            ("pull_request" | "pull_request_target", [pr]) if pr.number > 0 => Some(pr.number),
            _ => None,
        };
        Ok(RunEvidence {
            run: ActionsRunRef {
                run_id: self.id.to_string(),
                attempt,
                workflow_name: label(self.name.as_deref().unwrap_or(""), "GitHub Actions run"),
                pr_number,
            },
            workflow_id: self.workflow_id,
            event: self.event.clone(),
            branch: self.head_branch.clone(),
            status: self.status.clone(),
            started_at: self.run_started_at.unwrap_or(self.created_at),
            jobs: None,
            environments: vec![],
        })
    }
}

#[derive(Deserialize)]
struct JobsPage {
    total_count: usize,
    jobs: Vec<GitHubJob>,
}

#[derive(Deserialize)]
struct GitHubJob {
    id: u64,
    run_id: u64,
    run_attempt: Option<u32>,
    name: String,
    status: String,
    #[serde(default)]
    steps: Vec<GitHubStep>,
}

#[derive(Deserialize)]
struct GitHubStep {
    number: u32,
    name: String,
    status: String,
}

impl GitHubJob {
    fn into_job(mut self, run_id: u64, attempt: u32) -> Result<ActionsJob> {
        // Older response shapes do not echo the attempt; the endpoint itself is attempt-scoped.
        if self.id == 0
            || self.run_id != run_id
            || self.run_attempt.is_some_and(|value| value != attempt)
            || self.steps.len() > 100
            || !valid_job_label(&self.name)
            || self.steps.iter().any(|step| !valid_job_label(&step.name))
        {
            return Err(ProviderError::InvalidResponse);
        }
        self.steps.sort_unstable_by_key(|item| item.number);
        if self.steps.first().is_some_and(|step| step.number == 0)
            || self
                .steps
                .windows(2)
                .any(|steps| steps[0].number == steps[1].number)
        {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(ActionsJob {
            name: self.name,
            status: status(&self.status),
            steps: self
                .steps
                .into_iter()
                .map(|item| ActionsStep {
                    number: item.number,
                    name: item.name,
                    status: status(&item.status),
                })
                .collect(),
        })
    }
}

fn valid_job_label(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= 256 && !value.chars().any(char::is_control)
}

fn label(value: &str, fallback: &str) -> String {
    if value.trim().is_empty() {
        return fallback.to_owned();
    }
    value
        .chars()
        .take(256)
        .map(|character| {
            if character.is_control() {
                '�'
            } else {
                character
            }
        })
        .collect()
}

fn status(value: &str) -> String {
    if waiting(value) || matches!(value, "in_progress" | "completed") {
        value.to_owned()
    } else {
        "unknown".to_owned()
    }
}

#[cfg(test)]
#[path = "github_activity_tests.rs"]
mod tests;
