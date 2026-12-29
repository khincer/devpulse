use std::path::Path;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{CoreError, Project};

pub const TERRAFORM_HISTORY_LIMIT: usize = 100;

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerraformCounts {
    pub add: u32,
    pub change: u32,
    pub remove: u32,
    pub import: u32,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerraformOutcome {
    NoChanges,
    Changes,
    Failed,
    TimedOut,
    CliUnavailable,
    InvalidOutput,
    UnsupportedBackend,
}

impl TerraformOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoChanges => "no_changes",
            Self::Changes => "changes",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::CliUnavailable => "cli_unavailable",
            Self::InvalidOutput => "invalid_output",
            Self::UnsupportedBackend => "unsupported_backend",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "no_changes" => Some(Self::NoChanges),
            "changes" => Some(Self::Changes),
            "failed" => Some(Self::Failed),
            "timed_out" => Some(Self::TimedOut),
            "cli_unavailable" => Some(Self::CliUnavailable),
            "invalid_output" => Some(Self::InvalidOutput),
            "unsupported_backend" => Some(Self::UnsupportedBackend),
            _ => None,
        }
    }

    fn accepts(self, counts: Option<TerraformCounts>) -> bool {
        match self {
            Self::NoChanges => counts.is_some_and(|counts| {
                [counts.add, counts.change, counts.remove, counts.import] == [0; 4]
            }),
            Self::Changes => counts.is_some(),
            _ => counts.is_none(),
        }
    }
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerraformRun {
    pub id: Uuid,
    pub outcome: TerraformOutcome,
    pub counts: Option<TerraformCounts>,
    /// Project-relative; empty for the project root. `None` for previews saved before
    /// directories could be chosen, which always used the project root.
    pub working_directory: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
}

impl TerraformRun {
    pub fn is_valid(&self) -> bool {
        self.finished_at >= self.started_at && self.outcome.accepts(self.counts)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerraformPreview {
    pub outcome: TerraformOutcome,
    pub counts: Option<TerraformCounts>,
}

impl TerraformPreview {
    pub(crate) fn normalized(self) -> Self {
        if self.outcome.accepts(self.counts) {
            self
        } else {
            Self {
                outcome: TerraformOutcome::InvalidOutput,
                counts: None,
            }
        }
    }
}

/// Where the next preview would run.
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TerraformPreviewTarget {
    /// Project-relative; empty for the project root. `None` until the user chooses, unless the
    /// project root itself holds configuration.
    pub directory: Option<String>,
    /// The user chose this directory, rather than it being the project root by default.
    pub selected: bool,
    /// The directory exists inside the project, holds Terraform configuration now, and has a
    /// path short enough to run Terraform in.
    pub available: bool,
}

#[async_trait]
pub trait TerraformPlanner: Send + Sync {
    /// `directory` is the absolute working directory inside the project.
    async fn preview(&self, project: &Project, directory: &Path) -> TerraformPreview;
}

#[async_trait]
pub trait TerraformRepository: Send + Sync {
    async fn list_terraform_runs(&self, project_id: Uuid) -> Result<Vec<TerraformRun>, CoreError>;

    async fn append_terraform_run(
        &self,
        project_id: Uuid,
        run: &TerraformRun,
    ) -> Result<(), CoreError>;

    /// The directory the user chose for previews, if any.
    async fn terraform_directory(&self, project_id: Uuid) -> Result<Option<String>, CoreError>;

    async fn save_terraform_directory(
        &self,
        project_id: Uuid,
        directory: &str,
    ) -> Result<(), CoreError>;
}
