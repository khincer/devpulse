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

/// Stands in for Git 2.36 and older, which stop at an option they do not know.
fn git_without_since_as_filter(dir: &std::path::Path) -> super::GitInspector {
    let git = super::GitInspector::discover().executable.unwrap();
    let git = git.to_str().unwrap();
    #[cfg(windows)]
    let (name, script) = (
        "git.cmd",
        format!(
            "@echo off\r\nfor %%a in (%*) do echo %%a| findstr /c:\"since-as-filter\" >nul && exit /b 128\r\n\"{git}\" %*\r\n"
        ),
    );
    #[cfg(not(windows))]
    let (name, script) = (
        "git",
        format!(
            "#!/bin/sh\ncase \"$*\" in *since-as-filter*) exit 128;; esac\nexec '{git}' \"$@\"\n"
        ),
    );
    let path = dir.join(name);
    std::fs::write(&path, script).unwrap();
    #[cfg(not(windows))]
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    super::GitInspector {
        executable: Some(path),
    }
}

#[tokio::test]
async fn counts_commits_when_git_is_too_old_for_the_date_filter() {
    use devpulse_core::ProjectRootResolver;

    let dir = tempfile::tempdir().unwrap();
    let repository = dir.path().join("repository");
    std::fs::create_dir(&repository).unwrap();
    let root = crate::LocalProjectRoot.resolve(&repository).await.unwrap();
    let git = |days: i64, args: &[&str]| {
        let date = (chrono::Local::now() - chrono::Duration::days(days)).to_rfc3339();
        let output = std::process::Command::new("git")
            .current_dir(&root)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}");
    };
    git(0, &["init", "--quiet", "-b", "main"]);
    // The middle commit has a wrong clock, which would end a plain `--since` walk too early.
    for (days, subject) in [
        (300, "Too old"),
        (12, "Behind"),
        (900, "Wrong clock"),
        (5, "Tip"),
    ] {
        git(days, &["commit", "--allow-empty", "--quiet", "-m", subject]);
    }

    let old = git_without_since_as_filter(dir.path());
    assert!(
        old.read(&root, &["log", "--since-as-filter=2020-01-01"], None, false)
            .await
            .is_err()
    );
    let activity = old.commit_activity(&root).await.unwrap();
    assert_eq!(activity.days.iter().map(|day| day.commits).sum::<u32>(), 2);
    assert_eq!(
        activity,
        super::GitInspector::discover()
            .commit_activity(&root)
            .await
            .unwrap()
    );
}
