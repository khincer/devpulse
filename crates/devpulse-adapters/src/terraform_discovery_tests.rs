use std::{fs, path::Path};

use tempfile::TempDir;

use super::{Directory, Scan, TURN, TerraformModules, discover_within, open_root};

fn fill(directory: &Path, files: usize) {
    fs::create_dir_all(directory).unwrap();
    for file in 0..files {
        fs::write(directory.join(format!("file_{file:04}.txt")), "").unwrap();
    }
}

fn put(root: &Path, relative: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "# Configuration").unwrap();
}

fn discover(root: &TempDir, limit: usize) -> TerraformModules {
    discover_within(&fs::canonicalize(root.path()).unwrap(), limit).unwrap()
}

#[test]
fn a_deep_subtree_larger_than_the_limit_leaves_room_for_its_siblings() {
    let root = TempDir::new().unwrap();
    for folder in 0..40 {
        fill(&root.path().join(format!("aaa/cache/{folder:02}")), 40);
    }
    put(root.path(), "zzz/stacks/live/main.tf");
    let result = discover(&root, 800);
    assert_eq!(result.directories, ["zzz/stacks/live"]);
    assert!(result.incomplete);
}

#[test]
fn a_nested_large_subtree_does_not_starve_its_own_siblings() {
    let root = TempDir::new().unwrap();
    for folder in 0..40 {
        fill(&root.path().join(format!("work/aaa/{folder:02}")), 40);
    }
    put(root.path(), "work/zzz/live/main.tf");
    fill(&root.path().join("other"), 5);
    let result = discover(&root, 800);
    assert_eq!(result.directories, ["work/zzz/live"]);
    assert!(result.incomplete);
}

#[test]
fn a_huge_flat_directory_does_not_starve_its_siblings_or_its_own_configuration() {
    let root = TempDir::new().unwrap();
    fill(&root.path().join("aaa"), 1_500);
    put(root.path(), "aaa/a.tf");
    put(root.path(), "zzz/live/main.tf");
    let result = discover(&root, 600);
    assert_eq!(result.directories, ["aaa", "zzz/live"]);
    assert!(result.incomplete);
}

#[test]
fn a_directory_larger_than_one_turn_is_still_read_to_its_end() {
    let root = TempDir::new().unwrap();
    fill(root.path(), 900);
    put(root.path(), "zzz/main.tf");
    put(root.path(), "zzz.tf");
    let result = discover(&root, 4_000);
    assert_eq!(result.directories, ["", "zzz"]);
    assert!(!result.incomplete);
}

#[test]
fn a_scan_that_ends_exactly_at_the_limit_is_complete() {
    let root = TempDir::new().unwrap();
    fill(root.path(), 9);
    put(root.path(), "main.tf");
    let exact = discover(&root, 10);
    assert_eq!(exact.directories, [""]);
    assert!(!exact.incomplete);
    assert!(discover(&root, 9).incomplete);
}

#[test]
fn a_nested_repository_larger_than_the_limit_is_still_an_exclusion() {
    let root = TempDir::new().unwrap();
    let copy = root.path().join("copy");
    fill(&copy, 300);
    put(root.path(), "copy/!first.tf");
    fs::write(copy.join(".git"), "gitdir: elsewhere").unwrap();
    put(root.path(), "live/main.tf");
    let result = discover(&root, 100);
    assert_eq!(result.directories, ["live"]);
    assert!(!result.incomplete);
}

/// Changes the project after the scan has read the first part of its root.
fn discover_during(root: &TempDir, change: impl FnOnce(&Path)) -> TerraformModules {
    let ancestry = open_root(&fs::canonicalize(root.path()).unwrap()).unwrap();
    let handle = ancestry.last().unwrap();
    let mut scan = Scan {
        remaining: 4_000,
        result: TerraformModules::default(),
    };
    let mut directory = Directory::new(String::new(), String::new(), 0);
    scan.list(&mut directory, handle).unwrap();
    assert!(
        directory.listed.is_some(),
        "the root must need another pass"
    );
    change(root.path());
    while !directory.finished() {
        scan.advance(&mut directory, handle, TURN);
    }
    scan.result
}

#[test]
fn a_file_removed_during_a_scan_does_not_hide_a_later_configuration() {
    let root = TempDir::new().unwrap();
    fill(root.path(), TURN);
    put(root.path(), "live/main.tf");
    let result = discover_during(&root, |root| {
        fs::remove_file(root.join("file_0000.txt")).unwrap();
    });
    assert_eq!(result.directories, ["live"]);
    assert!(!result.incomplete);
}

#[test]
fn a_file_added_during_a_scan_does_not_list_a_configuration_twice() {
    let root = TempDir::new().unwrap();
    fill(root.path(), TURN - 1);
    put(root.path(), "live/main.tf");
    fs::write(root.path().join("zzz.txt"), "").unwrap();
    let result = discover_during(&root, |root| {
        fs::write(root.join("added.txt"), "").unwrap();
    });
    assert_eq!(result.directories, ["live"]);
    assert!(!result.incomplete);
}
