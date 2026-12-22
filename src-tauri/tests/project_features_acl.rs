#[test]
fn main_window_can_discover_terraform_modules_and_edit_local_health() {
    let manifest = include_str!("../build.rs");
    let capability = include_str!("../capabilities/main.json");
    for (command, permission) in [
        ("list_terraform_modules", "allow-list-terraform-modules"),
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
