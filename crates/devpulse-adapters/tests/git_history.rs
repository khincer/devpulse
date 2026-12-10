use std::{fs, path::Path, process::Command};

use devpulse_adapters::{GitInspector, LocalProjectRoot};
use devpulse_core::{CoreError, ProjectRootResolver};
use tempfile::tempdir;

fn git(root: &Path, args: &[&str]) -> String {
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
    let output = command
        .current_dir(root)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .unwrap();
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
    let uri = format!(
        "file://{}{}",
        if cfg!(windows) { "/" } else { "" },
        source.to_string_lossy().replace('\\', "/")
    );
    git(
        dir.path(),
        &["clone", "--quiet", "--depth=1", &uri, "shallow"],
    );
    let shallow = LocalProjectRoot
        .resolve(&dir.path().join("shallow"))
        .await
        .unwrap();
    let page = GitInspector::discover()
        .history(&shallow, None)
        .await
        .unwrap();
    assert_eq!(page.commits.len(), 1);
    assert_eq!(page.commits[0].id, tip);
    assert_eq!(page.commits[0].parents, vec![parent]);
    assert!(page.commits[0].shallow && page.next_cursor.is_none());
}
