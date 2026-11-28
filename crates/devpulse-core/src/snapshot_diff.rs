use serde::Serialize;

use crate::ProjectSnapshot;

/// Signed differences of u32 counts fit exactly in the TypeScript number type.
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SnapshotDiff {
    pub branch_changed: bool,
    pub head_changed: bool,
    pub upstream_changed: bool,
    pub divergence_known: bool,
    #[cfg_attr(feature = "specta", specta(type = i32))]
    pub ahead: i64,
    #[cfg_attr(feature = "specta", specta(type = i32))]
    pub behind: i64,
    #[cfg_attr(feature = "specta", specta(type = i32))]
    pub staged: i64,
    #[cfg_attr(feature = "specta", specta(type = i32))]
    pub unstaged: i64,
    #[cfg_attr(feature = "specta", specta(type = i32))]
    pub untracked: i64,
    #[cfg_attr(feature = "specta", specta(type = i32))]
    pub conflicted: i64,
}

impl ProjectSnapshot {
    /// Returns current counts minus previous counts for snapshots of the same project.
    pub fn diff_from(&self, previous: &Self) -> Option<SnapshotDiff> {
        if self.project_id != previous.project_id {
            return None;
        }

        let current = &self.git;
        let previous = &previous.git;
        let divergence_known = current.divergence_known && previous.divergence_known;
        let (ahead, behind) = if divergence_known {
            (
                delta(current.ahead, previous.ahead),
                delta(current.behind, previous.behind),
            )
        } else {
            (0, 0)
        };
        Some(SnapshotDiff {
            branch_changed: current.branch != previous.branch,
            head_changed: current.head != previous.head,
            upstream_changed: current.upstream != previous.upstream,
            divergence_known,
            ahead,
            behind,
            staged: delta(current.staged, previous.staged),
            unstaged: delta(current.unstaged, previous.unstaged),
            untracked: delta(current.untracked, previous.untracked),
            conflicted: delta(current.conflicted, previous.conflicted),
        })
    }
}

fn delta(current: u32, previous: u32) -> i64 {
    i64::from(current) - i64::from(previous)
}
