use super::parse_status;
use devpulse_core::GitStatusReport;

#[test]
fn parses_branch_drift_and_counts_without_treating_a_rename_source_as_a_record() {
    let fixture = b"# branch.oid 0123456789abcdef0123456789abcdef01234567\0\
        # branch.head main\0# branch.upstream origin/main\0# branch.ab +3 -2\0\
        1 .M N... 100644 100644 100644 abcd abcd dirty filename\0\
        2 R. N... 100644 100644 100644 abcd abcd R100 moved file\0? original filename\0\
        u UU N... 100644 100644 100644 100644 abcd abcd abcd conflicted\0\
        ? untracked file\0";
    assert_eq!(
        parse_status(fixture).unwrap(),
        GitStatusReport {
            branch: Some("main".into()),
            head: Some("0123456789abcdef0123456789abcdef01234567".into()),
            upstream: Some("origin/main".into()),
            divergence_known: true,
            ahead: 3,
            behind: 2,
            staged: 1,
            unstaged: 1,
            untracked: 1,
            conflicted: 1,
        },
    );
}

#[test]
fn rejects_output_without_the_expected_branch_metadata() {
    assert!(parse_status(b"\0").is_err());
}

#[test]
fn distinguishes_missing_upstream_ref_from_observed_zero_divergence() {
    let missing = b"# branch.oid 0123456789abcdef0123456789abcdef01234567\0\
        # branch.head main\0# branch.upstream origin/main\0";
    let synchronized = b"# branch.oid 0123456789abcdef0123456789abcdef01234567\0\
        # branch.head main\0# branch.upstream origin/main\0# branch.ab +0 -0\0";

    let missing = parse_status(missing).unwrap();
    let synchronized = parse_status(synchronized).unwrap();
    assert_eq!(missing.upstream.as_deref(), Some("origin/main"));
    assert!(!missing.divergence_known);
    assert!(synchronized.divergence_known);
    assert_eq!((synchronized.ahead, synchronized.behind), (0, 0));
}

#[test]
fn legacy_snapshot_json_does_not_treat_untracked_divergence_as_observed() {
    let legacy = r#"{"branch":"main","head":"abc","upstream":"origin/main",
        "ahead":0,"behind":0,"staged":0,"unstaged":0,"untracked":0,"conflicted":0}"#;
    let report: GitStatusReport = serde_json::from_str(legacy).unwrap();
    assert!(!report.divergence_known);
}
