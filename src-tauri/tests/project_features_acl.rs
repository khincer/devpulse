#[test]
fn main_window_can_use_project_feature_commands() {
    let manifest = include_str!("../build.rs");
    let capability = include_str!("../capabilities/main.json");
    for (command, permission) in [
        ("list_terraform_modules", "allow-list-terraform-modules"),
        ("get_terraform_target", "allow-get-terraform-target"),
        (
            "select_terraform_directory",
            "allow-select-terraform-directory",
        ),
        ("remove_project", "allow-remove-project"),
        ("get_git_commit_activity", "allow-get-git-commit-activity"),
        ("get_local_health", "allow-get-local-health"),
        ("set_local_health", "allow-set-local-health"),
    ] {
        assert!(
            manifest
                .lines()
                .any(|line| line.trim() == format!("\"{command}\",")),
            "missing application manifest command {command}"
        );
        assert!(
            capability
                .lines()
                .any(|line| line.trim().trim_end_matches(',') == format!("\"{permission}\"")),
            "missing main window permission {permission}"
        );
    }
}
