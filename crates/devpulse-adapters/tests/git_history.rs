use std::{fs, path::Path, process::Command};

use chrono::{DateTime, Days, Local, NaiveDate, NaiveTime};
use devpulse_adapters::{GitInspector, LocalProjectRoot};
use devpulse_core::{CoreError, GitCommitActivity, ProjectRootResolver};
use tempfile::tempdir;

fn git_command(root: &Path) -> Command {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(key);
        }
    }
    command.current_dir(root).args([
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "core.autocrlf=false",
    ]);
    command
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = git_command(root).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn commit(root: &Path, subject: &str) -> String {
    git(root, &["commit", "--allow-empty", "--quiet", "-m", subject]);
    git(root, &["rev-parse", "HEAD"])
}

/// Noon, so the local day is the same whatever the time zone of the machine.
fn noon(days_ago: u64) -> DateTime<Local> {
    (Local::now().date_naive() - Days::new(days_ago))
        .and_time(NaiveTime::from_hms_opt(12, 0, 0).unwrap())
        .and_local_timezone(Local)
        .unwrap()
}

fn commit_dated(root: &Path, subject: &str, author_days: u64, commit_days: u64) {
    let date = noon(commit_days).to_rfc3339();
    let status = git_command(root)
        .env("GIT_COMMITTER_DATE", &date)
        .args(["commit", "--allow-empty", "--quiet"])
        .args(["-m", subject, "--date", &noon(author_days).to_rfc3339()])
        .status()
        .unwrap();
    assert!(status.success());
}

fn commits_on(activity: &GitCommitActivity, days_ago: u64) -> (u32, bool) {
    let date: NaiveDate = noon(days_ago).date_naive();
    let day = activity.days.iter().find(|day| day.date == date).unwrap();
    (day.commits, day.complete)
}

fn total(activity: &GitCommitActivity) -> u32 {
    activity.days.iter().map(|day| day.commits).sum()
}

fn shallow_clone(dir: &Path, source: &Path, depth: u32) -> std::path::PathBuf {
    let uri = format!(
        "file://{}{}",
        if cfg!(windows) { "/" } else { "" },
        source.to_string_lossy().replace('\\', "/")
    );
    let depth = format!("--depth={depth}");
    git(dir, &["clone", "--quiet", &depth, &uri, "shallow"]);
    dir.join("shallow")
}

#[tokio::test]
async fn counts_author_days_across_every_ref_that_history_reads() {
    let dir = tempdir().unwrap();
    let root = LocalProjectRoot.resolve(dir.path()).await.unwrap();
    git(&root, &["init", "--quiet", "-b", "main"]);
    let inspector = GitInspector::discover();
    let empty = inspector.commit_activity(&root).await.unwrap();
    assert_eq!(total(&empty), 0);
    assert!(empty.days.iter().all(|day| day.complete));

    commit_dated(&root, "Too old", 300, 300);
    commit_dated(&root, "Rebased today, written long ago", 40, 0);
    commit_dated(&root, "Main", 10, 10);
    git(&root, &["checkout", "--quiet", "-b", "topic"]);
    commit_dated(&root, "Topic", 9, 9);
    let topic = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["update-ref", "refs/remotes/origin/topic", &topic]);
    git(&root, &["checkout", "--quiet", "main"]);
    git(&root, &["branch", "--quiet", "-D", "topic"]);
    git(&root, &["checkout", "--quiet", "--detach"]);
    commit_dated(&root, "Detached", 9, 9);
    git(&root, &["tag", "ignored"]);
    git(&root, &["checkout", "--quiet", "main"]);

    let activity = inspector.commit_activity(&root).await.unwrap();
    assert_eq!(commits_on(&activity, 40), (1, true));
    assert_eq!(commits_on(&activity, 10), (1, true));
    // The tagged commit is on no branch, so history does not list it either.
    assert_eq!(commits_on(&activity, 9), (1, true));
    assert_eq!(commits_on(&activity, 8), (0, true));
    assert_eq!(total(&activity), 3);
}

#[tokio::test]
async fn counts_commits_behind_one_with_an_old_commit_date() {
    let dir = tempdir().unwrap();
    let root = LocalProjectRoot.resolve(dir.path()).await.unwrap();
    git(&root, &["init", "--quiet", "-b", "main"]);
    commit_dated(&root, "Behind", 12, 12);
    commit_dated(&root, "Wrong clock", 900, 900);
    commit_dated(&root, "Tip", 5, 5);

    let activity = GitInspector::discover()
        .commit_activity(&root)
        .await
        .unwrap();
    assert_eq!(commits_on(&activity, 12), (1, true));
    assert_eq!(total(&activity), 2);
}

#[tokio::test]
async fn marks_days_that_a_shallow_clone_cannot_know() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "--quiet", "-b", "main"]);
    commit_dated(&source, "Cut off", 20, 20);
    commit_dated(&source, "Boundary", 12, 10);
    commit_dated(&source, "Tip", 5, 5);
    let clone = shallow_clone(dir.path(), &source, 2);
    let root = LocalProjectRoot.resolve(&clone).await.unwrap();

    let activity = GitInspector::discover()
        .commit_activity(&root)
        .await
        .unwrap();
    assert_eq!(commits_on(&activity, 20), (0, false));
    assert_eq!(commits_on(&activity, 12), (1, false));
    assert_eq!(commits_on(&activity, 10), (0, false));
    assert_eq!(commits_on(&activity, 9), (0, true));
    assert_eq!(commits_on(&activity, 5), (1, true));
}

#[tokio::test]
async fn a_shallow_boundary_older_than_the_range_hides_nothing() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "--quiet", "-b", "main"]);
    commit_dated(&source, "Cut off", 400, 400);
    commit_dated(&source, "Boundary", 300, 300);
    commit_dated(&source, "Tip", 5, 5);
    let clone = shallow_clone(dir.path(), &source, 2);
    let root = LocalProjectRoot.resolve(&clone).await.unwrap();

    let activity = GitInspector::discover()
        .commit_activity(&root)
        .await
        .unwrap();
    assert!(activity.days.iter().all(|day| day.complete));
    assert_eq!(total(&activity), 1);
}

#[tokio::test]
async fn activity_fails_instead_of_reporting_an_empty_range() {
    let dir = tempdir().unwrap();
    let root = LocalProjectRoot.resolve(dir.path()).await.unwrap();
    assert!(matches!(
        GitInspector::discover().commit_activity(&root).await,
        Err(CoreError::NotGitRoot)
    ));
}

#[tokio::test]
async fn reads_all_branch_tips_and_real_merge_parents_from_detached_head() {
    let dir = tempdir().unwrap();
    let root = LocalProjectRoot.resolve(dir.path()).await.unwrap();
    git(&root, &["init", "--quiet", "-b", "main"]);
    let base = commit(&root, "Base");
    git(&root, &["checkout", "--quiet", "-b", "topic"]);
    let topic = commit(&root, "Topic");
    git(&root, &["update-ref", "refs/remotes/origin/topic", &topic]);
    git(&root, &["checkout", "--quiet", "main"]);
    let main = commit(&root, "Main");
    git(
        &root,
        &["merge", "--quiet", "--no-ff", "topic", "-m", "Merge topic"],
    );
    let merge = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["checkout", "--quiet", "--detach", &base]);
    let detached = commit(&root, "Detached");

    let page = GitInspector::discover().history(&root, None).await.unwrap();
    assert_eq!(page.head.as_deref(), Some(detached.as_str()));
    assert!(
        page.branches
            .iter()
            .any(|b| b.name == "origin/topic" && b.remote && b.commit_id == topic)
    );
    let entry = page.commits.iter().find(|c| c.id == merge).unwrap();
    assert_eq!(entry.parents, vec![main, topic]);
    assert!(page.commits.iter().any(|c| c.id == detached));
    assert_eq!(page.commits.last().unwrap().id, base);
}

#[tokio::test]
async fn unborn_and_worktree_details_are_independent() {
    let dir = tempdir().unwrap();
    let root = LocalProjectRoot.resolve(dir.path()).await.unwrap();
    git(&root, &["init", "--quiet", "-b", "main"]);
    let inspector = GitInspector::discover();
    let page = inspector.history(&root, None).await.unwrap();
    assert!(page.head.is_none() && page.commits.is_empty());
    fs::write(root.join("rename from.txt"), "renamed").unwrap();
    fs::write(root.join("edited.txt"), "original").unwrap();
    git(&root, &["add", "--all"]);
    commit(&root, "First");
    git(&root, &["mv", "rename from.txt", "rename to.txt"]);
    fs::write(root.join("edited.txt"), "staged").unwrap();
    git(&root, &["add", "edited.txt"]);
    fs::write(root.join("edited.txt"), "unstaged").unwrap();
    for index in 0..201 {
        fs::write(root.join(format!("untracked-{index:03}")), "").unwrap();
    }
    let changes = inspector.changes(&root).await.unwrap();
    assert_eq!(changes.files.len(), 200);
    assert!(changes.truncated);
    assert_eq!(changes.status.untracked, 201);
    let edited = changes
        .files
        .iter()
        .find(|f| f.path == "edited.txt")
        .unwrap();
    assert_eq!(
        (edited.index.as_deref(), edited.worktree.as_deref()),
        (Some("M"), Some("M"))
    );
    let renamed = changes
        .files
        .iter()
        .find(|f| f.path == "rename to.txt")
        .unwrap();
    assert_eq!(renamed.original_path.as_deref(), Some("rename from.txt"));
}

#[tokio::test]
async fn continuations_reject_changed_tips() {
    let dir = tempdir().unwrap();
    let root = LocalProjectRoot.resolve(dir.path()).await.unwrap();
    git(&root, &["init", "--quiet", "-b", "main"]);
    for number in 0..51 {
        commit(&root, &format!("Commit {number}"));
    }
    let inspector = GitInspector::discover();
    let first = inspector.history(&root, None).await.unwrap();
    assert_eq!(first.commits.len(), 50);
    let cursor = first.next_cursor.unwrap();
    let next = inspector
        .history(&root, Some(cursor.clone()))
        .await
        .unwrap();
    assert_eq!(next.commits.len(), 1);
    assert_eq!(
        first.commits.last().unwrap().parents,
        vec![next.commits[0].id.clone()]
    );
    commit(&root, "New tip");
    assert!(matches!(
        inspector.history(&root, Some(cursor)).await,
        Err(CoreError::GitHistoryChanged)
    ));
}

#[tokio::test]
async fn shallow_history_keeps_the_unavailable_parent() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "--quiet", "-b", "main"]);
    let parent = commit(&source, "Parent");
    let tip = commit(&source, "Tip");
    let clone = shallow_clone(dir.path(), &source, 1);
    let shallow = LocalProjectRoot.resolve(&clone).await.unwrap();
    let page = GitInspector::discover()
        .history(&shallow, None)
        .await
        .unwrap();
    assert_eq!(page.commits.len(), 1);
    assert_eq!(page.commits[0].id, tip);
    assert_eq!(page.commits[0].parents, vec![parent]);
    assert!(page.commits[0].shallow && page.next_cursor.is_none());
}
