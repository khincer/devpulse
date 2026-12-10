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
