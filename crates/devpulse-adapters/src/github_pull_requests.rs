use std::{collections::HashSet, path::Path, time::Duration};

use devpulse_core::{
    Project, PullRequestCursor, PullRequestPage, PullRequestSummary, PullRequestUnavailable,
};
use serde::{Deserialize, de::IgnoredAny};
use tokio::time::timeout;
use zeroize::Zeroizing;

use crate::{
    deployment_cli::{neutral_cwd, run},
    deployment_github::{github_command, read_origin},
};

type Result<T> = std::result::Result<T, PullRequestUnavailable>;

const PAGE_SIZE: usize = 25;
const REVIEW_REQUEST_LIMIT: usize = 50;
const ORIGIN_TIMEOUT: Duration = Duration::from_secs(4);
const PAGE_TIMEOUT: Duration = Duration::from_secs(18);

const OPEN_PULL_REQUESTS: &str = r#"
query DevpulseOpenPullRequests($owner: String!, $name: String!, $after: String, $size: Int!, $reviewLimit: Int!) {
  viewer { id }
  repository(owner: $owner, name: $name) {
    nameWithOwner
    pullRequests(first: $size, after: $after, states: [OPEN], orderBy: {field: CREATED_AT, direction: DESC}) {
      pageInfo { hasNextPage endCursor }
      nodes {
        number title isDraft headRefName baseRefName headRefOid reviewDecision
        author { login }
        reviewRequests(first: $reviewLimit) {
          pageInfo { hasNextPage }
          nodes { requestedReviewer { __typename ... on User { id } } }
        }
      }
    }
  }
}
"#;

pub async fn list_open_pull_requests(
    project: &Project,
    cursor: Option<&PullRequestCursor>,
) -> PullRequestPage {
    if !project.trusted {
        return PullRequestPage::unavailable(PullRequestUnavailable::NotConfigured);
    }
    timeout(PAGE_TIMEOUT, fetch_page(&project.root_path, cursor))
        .await
        .unwrap_or(Err(PullRequestUnavailable::TimedOut))
        .unwrap_or_else(PullRequestPage::unavailable)
}

pub async fn pull_request_url(
    project: &Project,
    number: u32,
    expected_url: &str,
) -> Result<String> {
    if !project.trusted || number == 0 || expected_url.len() > 180 {
        return Err(PullRequestUnavailable::NotConfigured);
    }
    let repository = origin(&project.root_path).await?;
    checked_pull_request_url(&repository, number, expected_url)
}

async fn origin(root: &Path) -> Result<String> {
    Ok(timeout(ORIGIN_TIMEOUT, read_origin(root))
        .await
        .map_err(|_| PullRequestUnavailable::TimedOut)??)
}

async fn fetch_page(root: &Path, cursor: Option<&PullRequestCursor>) -> Result<PullRequestPage> {
    let repository = origin(root).await?;
    let after = checked_cursor(cursor, &repository)?;
    let (owner, name) = repository
        .split_once('/')
        .ok_or(PullRequestUnavailable::NotConfigured)?;
    let mut command = github_command()?;
    command
        .args([
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "--method",
            "POST",
        ])
        .arg("--raw-field")
        .arg(format!("query={OPEN_PULL_REQUESTS}"))
        .arg("--raw-field")
        .arg(format!("owner={owner}"))
        .arg("--raw-field")
        .arg(format!("name={name}"))
        .arg("--field")
        .arg(format!("size={PAGE_SIZE}"))
        .arg("--field")
        .arg(format!("reviewLimit={REVIEW_REQUEST_LIMIT}"));
    if let Some(after) = after {
        command.arg("--raw-field").arg(format!("after={after}"));
    }
    let bytes = Zeroizing::new(run(command, &neutral_cwd()?).await?);
    parse_page(&bytes, &repository, cursor)
}

fn canonical_url(repository: &str, number: u32) -> String {
    format!("https://github.com/{repository}/pull/{number}")
}

fn checked_pull_request_url(repository: &str, number: u32, expected_url: &str) -> Result<String> {
    let url = canonical_url(repository, number);
    if number == 0 || !url.eq_ignore_ascii_case(expected_url) {
        return Err(PullRequestUnavailable::StaleCursor);
    }
    Ok(url)
}

fn checked_cursor<'a>(
    cursor: Option<&'a PullRequestCursor>,
    repository: &str,
) -> Result<Option<&'a str>> {
    match cursor {
        None => Ok(None),
        Some(cursor) if !cursor.repository.eq_ignore_ascii_case(repository) => {
            Err(PullRequestUnavailable::StaleCursor)
        }
        Some(cursor) if !valid_token(&cursor.after) || !valid_token(&cursor.viewer) => {
            Err(PullRequestUnavailable::InvalidResponse)
        }
        Some(cursor) => Ok(Some(&cursor.after)),
    }
}

fn valid_token(value: &str) -> bool {
    (1..=1024).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_graphic())
}

fn valid_text(value: &str, max: usize) -> bool {
    value.len() <= max && !value.trim().is_empty() && !value.chars().any(char::is_control)
}

#[derive(Deserialize)]
struct Response {
    data: Option<PageData>,
    #[serde(default)]
    errors: Vec<IgnoredAny>,
}

#[derive(Deserialize)]
struct PageData {
    viewer: Viewer,
    repository: Option<Repository>,
}

#[derive(Deserialize)]
struct Viewer {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    name_with_owner: String,
    pull_requests: Connection<GithubPullRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection<T> {
    page_info: PageInfo,
    nodes: Vec<Option<T>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GithubPullRequest {
    number: u32,
    title: String,
    author: Option<Author>,
    is_draft: bool,
    head_ref_name: String,
    base_ref_name: String,
    head_ref_oid: String,
    review_decision: Option<String>,
    review_requests: Option<Connection<ReviewRequest>>,
}

#[derive(Deserialize)]
struct Author {
    login: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewRequest {
    requested_reviewer: Option<Reviewer>,
}

#[derive(Deserialize)]
struct Reviewer {
    #[serde(rename = "__typename")]
    kind: String,
    id: Option<String>,
}

fn parse_page(
    bytes: &[u8],
    repository: &str,
    cursor: Option<&PullRequestCursor>,
) -> Result<PullRequestPage> {
    let after = checked_cursor(cursor, repository)?;
    let response: Response =
        serde_json::from_slice(bytes).map_err(|_| PullRequestUnavailable::InvalidResponse)?;
    if !response.errors.is_empty() {
        return Err(PullRequestUnavailable::InvalidResponse);
    }
    let page = response
        .data
        .ok_or(PullRequestUnavailable::InvalidResponse)?;
    let viewer = page.viewer.id;
    if !valid_token(&viewer) {
        return Err(PullRequestUnavailable::InvalidResponse);
    }
    if cursor.is_some_and(|cursor| cursor.viewer != viewer) {
        return Err(PullRequestUnavailable::StaleCursor);
    }
    let repo = page
        .repository
        .ok_or(PullRequestUnavailable::RequestFailed)?;
    let canonical_repo = repo.name_with_owner;
    if !canonical_repo.eq_ignore_ascii_case(repository) {
        return Err(PullRequestUnavailable::InvalidResponse);
    }
    let Connection { page_info, nodes } = repo.pull_requests;
    if nodes.len() > PAGE_SIZE || (page_info.has_next_page && nodes.is_empty()) {
        return Err(PullRequestUnavailable::InvalidResponse);
    }
    let mut numbers = HashSet::with_capacity(nodes.len());
    let pull_requests = nodes
        .into_iter()
        .map(|node| {
            let pr = node.ok_or(PullRequestUnavailable::InvalidResponse)?;
            if !numbers.insert(pr.number) {
                return Err(PullRequestUnavailable::InvalidResponse);
            }
            pr.into_summary(&canonical_repo, &viewer)
        })
        .collect::<Result<Vec<_>>>()?;
    let next_cursor = if page_info.has_next_page {
        let next = page_info
            .end_cursor
            .filter(|token| valid_token(token) && Some(token.as_str()) != after)
            .ok_or(PullRequestUnavailable::InvalidResponse)?;
        Some(PullRequestCursor {
            repository: canonical_repo,
            viewer,
            after: next,
        })
    } else {
        None
    };
    Ok(PullRequestPage {
        pull_requests,
        next_cursor,
        unavailable: None,
    })
}

impl GithubPullRequest {
    fn into_summary(self, repository: &str, viewer: &str) -> Result<PullRequestSummary> {
        let author = self.author.map(|author| author.login);
        if self.number == 0
            || !valid_text(&self.title, 1024)
            || author.as_ref().is_some_and(|login| !valid_text(login, 64))
            || !valid_text(&self.head_ref_name, 1024)
            || !valid_text(&self.base_ref_name, 1024)
            || !matches!(self.head_ref_oid.len(), 40 | 64)
            || !self
                .head_ref_oid
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(PullRequestUnavailable::InvalidResponse);
        }
        let review_required = match self.review_decision.as_deref() {
            Some("REVIEW_REQUIRED") => Some(true),
            Some("APPROVED" | "CHANGES_REQUESTED") => Some(false),
            _ => None,
        };
        Ok(PullRequestSummary {
            number: self.number,
            title: self.title,
            author,
            is_draft: self.is_draft,
            head: self.head_ref_name,
            base: self.base_ref_name,
            head_sha: self.head_ref_oid.to_ascii_lowercase(),
            url: canonical_url(repository, self.number),
            review_required,
            viewer_review_requested: self
                .review_requests
                .as_ref()
                .and_then(|requests| viewer_requested(requests, viewer)),
        })
    }
}

fn viewer_requested(requests: &Connection<ReviewRequest>, viewer: &str) -> Option<bool> {
    if requests.nodes.len() > REVIEW_REQUEST_LIMIT {
        return None;
    }
    let mut incomplete = requests.page_info.has_next_page;
    for request in &requests.nodes {
        let reviewer = request
            .as_ref()
            .and_then(|request| request.requested_reviewer.as_ref());
        match reviewer {
            Some(reviewer) if reviewer.kind == "User" => match reviewer.id.as_deref() {
                Some(id) if id == viewer => return Some(true),
                Some(id) if valid_token(id) => {}
                _ => incomplete = true,
            },
            Some(reviewer) if matches!(reviewer.kind.as_str(), "Team" | "Bot" | "Mannequin") => {}
            _ => incomplete = true,
        }
    }
    (!incomplete).then_some(false)
}

#[cfg(test)]
#[path = "github_pull_requests_tests.rs"]
mod tests;
