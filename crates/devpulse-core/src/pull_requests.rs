use serde::{Deserialize, Serialize};

use crate::ProviderError;

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestCursor {
    pub repository: String,
    pub viewer: String,
    pub after: String,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PullRequestSummary {
    pub number: u32,
    pub title: String,
    pub author: Option<String>,
    pub is_draft: bool,
    pub head: String,
    pub base: String,
    pub head_sha: String,
    pub url: String,
    pub review_required: Option<bool>,
    pub viewer_review_requested: Option<bool>,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestUnavailable {
    NotConfigured,
    CliNotFound,
    AuthRequired,
    RequestFailed,
    InvalidResponse,
    TimedOut,
    StaleCursor,
}

impl From<ProviderError> for PullRequestUnavailable {
    fn from(error: ProviderError) -> Self {
        match error {
            ProviderError::NotConfigured => Self::NotConfigured,
            ProviderError::CliNotFound => Self::CliNotFound,
            ProviderError::AuthRequired => Self::AuthRequired,
            ProviderError::RequestFailed => Self::RequestFailed,
            ProviderError::InvalidResponse => Self::InvalidResponse,
            ProviderError::TimedOut => Self::TimedOut,
        }
    }
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PullRequestPage {
    pub pull_requests: Vec<PullRequestSummary>,
    pub next_cursor: Option<PullRequestCursor>,
    pub unavailable: Option<PullRequestUnavailable>,
}

impl PullRequestPage {
    pub fn unavailable(reason: PullRequestUnavailable) -> Self {
        Self {
            pull_requests: Vec::new(),
            next_cursor: None,
            unavailable: Some(reason),
        }
    }
}
