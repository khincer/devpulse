use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{CoreError, Project};

pub const DEPLOYMENT_CACHE_LIMIT: usize = 1000;

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeployProvider {
    Gh,
    Vercel,
    Railway,
    Aws,
}

impl DeployProvider {
    pub const ALL: [Self; 4] = [Self::Gh, Self::Vercel, Self::Railway, Self::Aws];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gh => "gh",
            Self::Vercel => "vercel",
            Self::Railway => "railway",
            Self::Aws => "aws",
        }
    }
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeploymentRecord {
    pub provider: DeployProvider,
    pub external_id: String,
    pub title: String,
    pub state: String,
    pub occurred_at: DateTime<Utc>,
    pub environment: Option<String>,
    pub revision: Option<String>,
    pub url: Option<String>,
}

impl DeploymentRecord {
    pub(crate) fn is_valid_for(&self, provider: DeployProvider) -> bool {
        self.provider == provider
            && bounded_text(&self.external_id, 512)
            && bounded_text(&self.title, 1024)
            && bounded_text(&self.state, 128)
            && self
                .environment
                .as_ref()
                .is_none_or(|text| bounded_text(text, 512))
            && self
                .revision
                .as_ref()
                .is_none_or(|text| bounded_text(text, 256))
            && self.url.as_ref().is_none_or(|url| bounded_text(url, 2048))
    }
}

fn bounded_text(text: &str, max_bytes: usize) -> bool {
    text.len() <= max_bytes && !text.trim().is_empty() && !text.chars().any(char::is_control)
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderError {
    NotConfigured,
    CliNotFound,
    AuthRequired,
    RequestFailed,
    InvalidResponse,
    TimedOut,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderOutcome {
    pub provider: DeployProvider,
    pub imported: u32,
    pub error: Option<ProviderError>,
}

#[async_trait]
pub trait DeploymentProvider: Send + Sync {
    async fn fetch(
        &self,
        project: &Project,
        provider: DeployProvider,
    ) -> Result<Vec<DeploymentRecord>, ProviderError>;
}

#[async_trait]
pub trait DeploymentRepository: Send + Sync {
    async fn list_deployments(&self, project_id: Uuid) -> Result<Vec<DeploymentRecord>, CoreError>;

    async fn merge_deployments(
        &self,
        project_id: Uuid,
        deployments: &[DeploymentRecord],
    ) -> Result<(), CoreError>;
}
