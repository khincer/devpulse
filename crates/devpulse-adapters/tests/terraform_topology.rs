use std::{fs, path::Path};

use devpulse_adapters::{TerraformRootStatus, inspect_terraform_root, inspect_terraform_topology};
use devpulse_core::{CoreError, TerraformNodeKind, TerraformTopologyWarning};
use tempfile::TempDir;

fn put(root: &Path, path: &str, contents: &str) {
    fs::write(root.join(path), contents).unwrap();
}

#[test]
fn root_check_distinguishes_an_empty_graph_from_absent_configuration() {
    let temp = TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    assert_eq!(
        inspect_terraform_root(&root),
        Ok(TerraformRootStatus::NoRootConfiguration)
    );
    fs::create_dir(root.join("infra")).unwrap();
    put(&root, "infra/main.tf", r#"resource "nested" "main" {}"#);
    assert_eq!(
        inspect_terraform_root(&root),
        Ok(TerraformRootStatus::NoRootConfiguration)
    );
    put(&root, "main.tf", "# Configuration can have no graph nodes.");
    assert_eq!(
        inspect_terraform_root(&root),
        Ok(TerraformRootStatus::ConfigurationRead)
    );
    put(&root, "main.tf", r#"resource "root" "main" {}"#);
    assert_eq!(
        inspect_terraform_root(&root),
        Ok(TerraformRootStatus::ConfigurationRead)
    );
}

#[test]
fn root_check_reports_warnings_and_an_unavailable_root_separately() {
    let temp = TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    assert_eq!(
        inspect_terraform_root(&root.join("missing")),
        Err(CoreError::InvalidProjectFolder)
    );
    put(&root, "ignored.tf.json", "{}");
    assert_eq!(
        inspect_terraform_root(&root),
        Ok(TerraformRootStatus::Warnings)
    );
    fs::remove_file(root.join("ignored.tf.json")).unwrap();
    put(&root, "broken.tf", "resource {");
    assert_eq!(
        inspect_terraform_root(&root),
        Ok(TerraformRootStatus::Warnings)
    );
}

#[tokio::test]
async fn root_check_and_topology_ignore_dotfiles_and_directories_with_terraform_suffixes() {
    let temp = TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    put(&root, ".scratch.tf", r#"resource "ignored" "main" {}"#);
    put(&root, ".scratch.tf.json", "{}");
    assert_eq!(
        inspect_terraform_root(&root),
        Ok(TerraformRootStatus::NoRootConfiguration)
    );
    fs::create_dir(root.join("scratch.tf")).unwrap();
    fs::create_dir(root.join("scratch.tf.json")).unwrap();
    put(
        &root,
        "scratch.tf/main.tf",
        r#"resource "nested" "main" {}"#,
    );
    assert_eq!(
        inspect_terraform_root(&root),
        Ok(TerraformRootStatus::NoRootConfiguration)
    );
    let topology = inspect_terraform_topology(&root, None).await.unwrap();
    assert!(topology.nodes.is_empty());
    assert!(topology.warnings.is_empty());
}

#[test]
fn root_check_reports_warnings_when_directory_enumeration_is_bounded() {
    let temp = TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    for i in 0..4_097 {
        put(&root, &format!("{i}.txt"), "");
    }
    assert_eq!(
        inspect_terraform_root(&root),
        Ok(TerraformRootStatus::Warnings)
    );
}

#[tokio::test]
async fn direct_references_across_files_include_modules_data_and_nested_arguments() {
    let temp = TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    put(
        &root,
        "network.tf",
        r#"
resource "example_network" "main" {}
data "example_image" "selected" {}
module "identity" { source = "secret-module-source" }
"#,
    );
    put(
        &root,
        "compute.tf",
        r#"
resource "example_instance" "main" {
  depends_on = [example_network.main, module.identity]
  settings {
    network = example_network.main.id
    image   = data.example_image.selected.id
    owner   = module.identity[0].identity
    token   = "hidden-token"
  }
}
"#,
    );
    let graph = inspect_terraform_topology(&root, None).await.unwrap();
    let nodes: Vec<_> = graph
        .nodes
        .iter()
        .map(|node| (node.address.as_str(), node.kind))
        .collect();
    assert_eq!(
        nodes,
        [
            ("data.example_image.selected", TerraformNodeKind::DataSource),
            ("example_instance.main", TerraformNodeKind::Resource),
            ("example_network.main", TerraformNodeKind::Resource),
            ("module.identity", TerraformNodeKind::Module),
        ]
    );
    let edges: Vec<_> = graph
        .dependencies
        .iter()
        .map(|edge| (edge.dependent.as_str(), edge.dependency.as_str()))
        .collect();
    assert_eq!(
        edges,
        [
            ("example_instance.main", "data.example_image.selected"),
            ("example_instance.main", "example_network.main"),
            ("example_instance.main", "module.identity"),
        ]
    );
    assert!(graph.warnings.is_empty());
    let serialized = serde_json::to_string(&graph).unwrap();
    assert!(!serialized.contains("hidden-token"));
    assert!(!serialized.contains("secret-module-source"));
}

#[tokio::test]
async fn traversals_ignore_literals_and_shadowed_names_but_keep_template_references() {
    let temp = TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    put(
        &root,
        "main.tf",
        r#"
resource "example" "shadowed" {}
resource "example" "source" {}
resource "example" "user" {
  literal = "example.shadowed.id"
  items = [for example in example.source.items : example.shadowed.id]
  rendered = "%{ for example in example.source.items }${example.shadowed.id}%{ endfor }"
  selected = "${example.source.id}"
  dynamic "child" {
    iterator = example
    for_each = example.source.items
    content {
      shadowed = example.shadowed.id
    }
  }
}
"#,
    );
    let graph = inspect_terraform_topology(&root, None).await.unwrap();
    assert!(graph.warnings.is_empty());
    assert_eq!(graph.dependencies.len(), 1);
    assert_eq!(graph.dependencies[0].dependent, "example.user");
    assert_eq!(graph.dependencies[0].dependency, "example.source");
}

#[tokio::test]
async fn unsupported_and_malformed_inputs_do_not_look_like_a_clean_empty_module() {
    let temp = TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    put(
        &root,
        "broken.tf",
        "invalid argument = 'not a native HCL expression'",
    );
    put(
        &root,
        "ignored.tf.json",
        r#"{"resource":{"secret_json":{"main":{}}}}"#,
    );
    put(&root, "terraform.tfstate", r#"{"secret_state":"value"}"#);
    put(
        &root,
        "override.tf",
        r#"resource "secret_override" "main" {}"#,
    );
    let graph = inspect_terraform_topology(&root, None).await.unwrap();
    assert!(graph.nodes.is_empty());
    assert!(
        graph
            .warnings
            .contains(&TerraformTopologyWarning::InvalidSyntax)
    );
    assert!(
        graph
            .warnings
            .contains(&TerraformTopologyWarning::UnsupportedFiles)
    );
    assert!(!serde_json::to_string(&graph).unwrap().contains("secret_"));
}

#[tokio::test]
async fn deeply_nested_expressions_are_rejected_without_stopping_other_files() {
    let temp = TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let deep = format!("argument = {}0{}\n", "[".repeat(200), "]".repeat(200));
    put(&root, "deep.tf", &deep);
    put(&root, "ordinary.tf", r#"resource "fallback" "main" {}"#);
    let graph = inspect_terraform_topology(&root, None).await.unwrap();
    assert_eq!(graph.nodes.len(), 1);
    assert_eq!(graph.nodes[0].address, "fallback.main");
    assert!(
        graph
            .warnings
            .contains(&TerraformTopologyWarning::InvalidSyntax)
    );
}

#[tokio::test]
async fn subdirectory_reads_only_the_selected_module_and_rejects_parent_paths() {
    let temp = TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    fs::create_dir_all(root.join("infra/child")).unwrap();
    put(&root, "project.tf", r#"resource "root_only" "main" {}"#);
    put(&root, "infra/main.tf", r#"resource "selected" "main" {}"#);
    put(
        &root,
        "infra/child/main.tf",
        r#"resource "child_only" "main" {}"#,
    );
    let graph = inspect_terraform_topology(&root, Some("infra"))
        .await
        .unwrap();
    assert_eq!(graph.nodes.len(), 1);
    assert_eq!(graph.nodes[0].address, "selected.main");
    assert_eq!(
        inspect_terraform_topology(&root, Some("infra/../../outside"))
            .await
            .unwrap_err(),
        CoreError::InvalidProjectFolder,
    );
}

#[tokio::test]
async fn oversized_module_files_and_graphs_are_bounded_with_a_warning() {
    let temp = TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    put(&root, "large.tf", &" ".repeat(512 * 1024));
    let definitions: String = (0..400)
        .map(|i| format!("resource \"example\" \"declaration_{i}\" {{}}\n"))
        .collect();
    put(&root, "main.tf", &definitions);
    let graph = inspect_terraform_topology(&root, None).await.unwrap();
    assert!(!graph.nodes.is_empty() && graph.nodes.len() < 400);
    assert!(
        graph
            .warnings
            .contains(&TerraformTopologyWarning::InputLimit)
    );
    assert!(
        graph
            .warnings
            .contains(&TerraformTopologyWarning::GraphLimit)
    );
}

#[tokio::test]
async fn linked_files_and_directories_cannot_supply_external_declarations() {
    let project = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let root = fs::canonicalize(project.path()).unwrap();
    let outside = fs::canonicalize(outside.path()).unwrap();
    put(&outside, "outside.tf", r#"resource "external" "main" {}"#);
    fs::hard_link(outside.join("outside.tf"), root.join("outside.tf")).unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, root.join("extern-dir.tf")).unwrap();
    #[cfg(windows)]
    {
        let script = "New-Item -ItemType Junction -Path $env:DEVPULSE_TEST_LINK -Target $env:DEVPULSE_TEST_TARGET | Out-Null";
        let status = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("DEVPULSE_TEST_LINK", project.path().join("extern-dir.tf"))
            .env("DEVPULSE_TEST_TARGET", &outside)
            .status()
            .unwrap();
        assert!(status.success());
    }

    let graph = inspect_terraform_topology(&root, None).await.unwrap();
    assert!(graph.nodes.is_empty());
    assert!(
        graph
            .warnings
            .contains(&TerraformTopologyWarning::UnreadableFile)
    );
    fs::remove_file(root.join("outside.tf")).unwrap();
    assert_eq!(
        inspect_terraform_root(&root),
        Ok(TerraformRootStatus::Warnings),
        "a linked directory must not be treated as an ordinary ignored directory"
    );
    assert_eq!(
        inspect_terraform_topology(&root, Some("extern-dir.tf"))
            .await
            .unwrap_err(),
        CoreError::InvalidProjectFolder,
    );
}
