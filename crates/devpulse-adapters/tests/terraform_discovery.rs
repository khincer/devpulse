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
