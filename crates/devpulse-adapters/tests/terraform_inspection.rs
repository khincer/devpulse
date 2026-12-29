use std::{fs, path::Path};

use devpulse_adapters::{TerraformInspection, TerraformRootStatus, inspect_terraform_project};
use tempfile::TempDir;

fn inspect(files: &[(&str, &str)]) -> TerraformInspection {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    for (file, content) in files {
        let path = root.join(Path::new(file));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    inspect_terraform_project(&root).unwrap()
}

fn inspection(root: TerraformRootStatus, nested: u32, incomplete: bool) -> TerraformInspection {
    TerraformInspection {
        root,
        nested,
        incomplete,
    }
}

#[test]
fn counts_nested_configuration_separately_from_the_root() {
    assert_eq!(
        inspect(&[("readme.md", "")]),
        inspection(TerraformRootStatus::NoRootConfiguration, 0, false)
    );
    assert_eq!(
        inspect(&[("live/a/main.tf", ""), ("live/b/main.tf.json", "{}")]),
        inspection(TerraformRootStatus::NoRootConfiguration, 2, false)
    );
    assert_eq!(
        inspect(&[("main.tf", "locals {}"), ("live/main.tf", "")]),
        inspection(TerraformRootStatus::ConfigurationRead, 1, false)
    );
    assert_eq!(
        inspect(&[("main.tf.json", "{}")]),
        inspection(TerraformRootStatus::Warnings, 0, false)
    );
}

#[test]
fn an_incomplete_scan_keeps_what_it_found() {
    let deep = format!("{}main.tf", "a/".repeat(33));
    assert_eq!(
        inspect(&[("live/main.tf", ""), (&deep, "")]),
        inspection(TerraformRootStatus::NoRootConfiguration, 1, true)
    );
}
