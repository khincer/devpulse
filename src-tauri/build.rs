fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "list_projects",
            "register_project",
            "set_project_trust",
            "capture_snapshot",
            "list_snapshots",
            "compare_snapshots",
            "list_toolchain",
            "inspect_environment",
            "refresh_all",
            "list_deployments",
            "refresh_deployments",
            "list_monitor_history",
            "check_monitors",
            "list_terraform_runs",
            "preview_terraform",
        ]),
    ))
    .expect("configure Devpulse capabilities");
}
