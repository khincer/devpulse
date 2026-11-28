use chrono::{TimeZone, Utc};
use devpulse_core::{GitStatusReport, ProjectSnapshot};
use uuid::Uuid;

fn snapshot(project_id: u128, git: GitStatusReport) -> ProjectSnapshot {
    ProjectSnapshot {
        id: Uuid::new_v4(),
        project_id: Uuid::from_u128(project_id),
        captured_at: Utc.timestamp_opt(2_000, 0).unwrap(),
        git,
    }
}

#[test]
fn compares_older_values_against_newer_values_without_unsigned_underflow() {
    let previous = snapshot(
        1,
        GitStatusReport {
            branch: Some("main".into()),
            divergence_known: true,
            ahead: 1,
            behind: 2,
            staged: u32::MAX,
            unstaged: 5,
            ..Default::default()
        },
    );
    let current = snapshot(
        1,
        GitStatusReport {
            branch: Some("feature".into()),
            head: Some("new".into()),
            divergence_known: true,
            ahead: 4,
            untracked: 7,
            conflicted: 1,
            ..Default::default()
        },
    );

    let diff = current.diff_from(&previous).unwrap();
    assert!(diff.branch_changed);
    assert!(diff.head_changed);
    assert!(!diff.upstream_changed);
    assert!(diff.divergence_known);
    assert_eq!(diff.ahead, 3);
    assert_eq!(diff.behind, -2);
    assert_eq!(diff.staged, -4_294_967_295);
    assert_eq!(diff.unstaged, -5);
    assert_eq!(diff.untracked, 7);
    assert_eq!(diff.conflicted, 1);
}

#[test]
fn rejects_diffing_snapshots_from_different_projects() {
    let previous = snapshot(1, GitStatusReport::default());
    let current = snapshot(2, GitStatusReport::default());

    assert!(current.diff_from(&previous).is_none());
}

#[test]
fn does_not_compute_divergence_deltas_when_one_snapshot_lacks_counts() {
    let previous = snapshot(
        1,
        GitStatusReport {
            upstream: Some("origin/main".into()),
            divergence_known: true,
            ahead: 2,
            ..Default::default()
        },
    );
    let current = snapshot(
        1,
        GitStatusReport {
            upstream: Some("origin/main".into()),
            ..Default::default()
        },
    );

    let diff = current.diff_from(&previous).unwrap();
    assert!(!diff.divergence_known);
    assert_eq!((diff.ahead, diff.behind), (0, 0));
}
