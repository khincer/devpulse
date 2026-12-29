use std::{fs, path::Path};

use devpulse_adapters::discover_terraform_modules;
use tempfile::TempDir;

fn put(root: &Path, relative: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "# Configuration").unwrap();
}

#[test]
fn discovers_module_directories_recursively_in_stable_order() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    for file in [
        "infra/staging/main.tf",
        "infra/prod/main.tf",
        "infra/prod/vars.tf",
        "main.tf",
        "infra/.terraform/modules/cache/main.tf",
        "dist/copied/main.tf",
        ".git/main.tf",
        "infra/ignored/.hidden.tf",
    ] {
        put(&root, file);
    }
    fs::create_dir(root.join("fake.tf")).unwrap();
    let result = discover_terraform_modules(&root).unwrap();
    assert_eq!(result.directories, ["", "infra/prod", "infra/staging"]);
    assert!(!result.incomplete);
}

#[test]
fn does_not_follow_a_link_to_another_directory() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let outside = TempDir::new().unwrap();
    put(outside.path(), "private/main.tf");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), root.join("linked")).unwrap();
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(root.join("linked"))
            .arg(outside.path())
            .status()
            .unwrap();
        assert!(status.success());
    }
    let result = discover_terraform_modules(&root).unwrap();
    assert!(result.directories.is_empty());
    assert!(!result.incomplete);
}

#[test]
fn reports_an_incomplete_scan_at_the_depth_limit() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    put(&root, &format!("{}main.tf", "a/".repeat(33)));
    let result = discover_terraform_modules(&root).unwrap();
    assert!(result.directories.is_empty());
    assert!(result.incomplete);
}
#[test]
fn discovers_modules_across_directory_enumeration_batches() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    for index in 0..600 {
        put(&root, &format!("entry_{index:04}.txt"));
    }
    put(&root, "nested/main.tf");
    let result = discover_terraform_modules(&root).unwrap();
    assert_eq!(result.directories, ["nested"]);
    assert!(!result.incomplete);
}

/// Mirrors a repository whose agent worktrees alone hold more entries than the old scan limit.
#[test]
fn a_huge_worktree_folder_does_not_hide_configuration_in_a_sibling() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let copy = root.join(".claude/worktrees/feature");
    for folder in 0..45 {
        let folder = copy.join(format!("src/part_{folder:02}"));
        fs::create_dir_all(&folder).unwrap();
        for file in 0..100 {
            fs::write(folder.join(format!("file_{file:03}.txt")), "").unwrap();
        }
    }
    fs::write(copy.join(".git"), "gitdir: elsewhere").unwrap();
    put(
        &root,
        ".claude/worktrees/feature/zeta-platform/live/main.tf",
    );
    put(&root, "zeta-platform/live/main.tf");
    put(&root, "zeta-platform/modules/network/main.tf");

    let result = discover_terraform_modules(&root).unwrap();
    assert_eq!(
        result.directories,
        ["zeta-platform/live", "zeta-platform/modules/network"]
    );
    assert!(!result.incomplete);
}

#[test]
fn nested_repositories_are_excluded_without_marking_the_scan_incomplete() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    // The registered root is itself a repository.
    fs::create_dir(root.join(".git")).unwrap();
    put(&root, "main.tf");
    put(&root, "clone/main.tf");
    put(&root, "clone/deep/main.tf");
    fs::create_dir(root.join("clone/.git")).unwrap();
    put(&root, "worktree/!first.tf");
    fs::write(root.join("worktree/.git"), "gitdir: elsewhere").unwrap();

    let result = discover_terraform_modules(&root).unwrap();
    assert_eq!(result.directories, [""]);
    assert!(!result.incomplete);
}

#[test]
fn discovers_directories_that_only_hold_json_configuration() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    put(&root, "generated/live/main.tf.json");
    put(&root, "docs/example.json");
    let result = discover_terraform_modules(&root).unwrap();
    assert_eq!(result.directories, ["generated/live"]);
    assert!(!result.incomplete);
}

/// Reads a real checkout without changing it: set DEVPULSE_DISCOVERY_ROOT and run with --ignored.
#[test]
#[ignore = "needs DEVPULSE_DISCOVERY_ROOT"]
fn prints_the_configurations_in_a_local_checkout() {
    let root = std::env::var_os("DEVPULSE_DISCOVERY_ROOT").expect("DEVPULSE_DISCOVERY_ROOT");
    let root = fs::canonicalize(root).unwrap();
    let started = std::time::Instant::now();
    let result = discover_terraform_modules(&root).unwrap();
    println!("{result:#?}\nscanned in {:?}", started.elapsed());
}
