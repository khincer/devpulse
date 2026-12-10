use serde::{Deserialize, Serialize};

use crate::GitStatusReport;

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GitHistoryCursor {
    pub offset: u32,
    pub snapshot: String,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitCommit {
    pub id: String,
    pub parents: Vec<String>,
    pub subject: String,
    pub author: String,
    pub date: String,
    pub shallow: bool,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct GitBranch {
    pub name: String,
    pub commit_id: String,
    pub remote: bool,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitHistoryPage {
    pub commits: Vec<GitCommit>,
    pub head: Option<String>,
    pub branches: Vec<GitBranch>,
    pub next_cursor: Option<GitHistoryCursor>,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitChangeKind {
    Tracked,
    Untracked,
    Conflict,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitChange {
    pub path: String,
    pub original_path: Option<String>,
    pub index: Option<String>,
    pub worktree: Option<String>,
    pub kind: GitChangeKind,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitChanges {
    pub status: GitStatusReport,
    pub files: Vec<GitChange>,
    pub truncated: bool,
}
