#[test]
fn main_window_can_invoke_the_background_terraform_check() {
    let manifest = include_str!("../build.rs");
    let capability = include_str!("../capabilities/main.json");
    assert!(
        manifest
            .lines()
            .any(|line| line.trim() == "\"get_terraform_check\","),
        "the app manifest must generate the get_terraform_check permission"
    );
    assert!(
        capability
            .lines()
            .any(|line| line.trim().trim_end_matches(',') == "\"allow-get-terraform-check\""),
        "the main window must be granted the get_terraform_check permission"
    );
}
