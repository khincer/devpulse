use chrono::{DateTime, Utc};
use serde::Serialize;

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TerraformNodeKind {
    Resource,
    DataSource,
    Module,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct TerraformNode {
    pub address: String,
    pub kind: TerraformNodeKind,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct TerraformDependency {
    pub dependent: String,
    pub dependency: String,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialOrd, Ord, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TerraformTopologyWarning {
    UnsupportedFiles,
    UnreadableFile,
    InvalidSyntax,
    UnsupportedDeclaration,
    DuplicateDeclaration,
    InputLimit,
    GraphLimit,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct TerraformTopology {
    pub nodes: Vec<TerraformNode>,
    pub dependencies: Vec<TerraformDependency>,
    pub warnings: Vec<TerraformTopologyWarning>,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TerraformCheckStatus {
    ConfigurationRead,
    Warnings,
    NoRootConfiguration,
    Unavailable,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TerraformCheckSummary {
    /// The project root's own configuration.
    pub status: TerraformCheckStatus,
    /// Directories below the root that hold configuration, reusable modules included.
    pub nested_configurations: u32,
    /// Some folders were not read, so more configuration may exist.
    pub scan_incomplete: bool,
    pub checked_at: DateTime<Utc>,
}

impl TerraformCheckSummary {
    pub fn new(
        status: TerraformCheckStatus,
        nested_configurations: u32,
        scan_incomplete: bool,
    ) -> Self {
        Self {
            status,
            nested_configurations,
            scan_incomplete,
            checked_at: Utc::now(),
        }
    }
}
