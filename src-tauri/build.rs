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
            "get_project_activity",
            "get_actions_run_detail",
            "get_project_note",
            "save_project_note",
            "get_startup_state",
            "set_startup_enabled",
            "list_monitor_history",
            "check_monitors",
            "list_terraform_runs",
            "preview_terraform",
        ]),
    ))
    .expect("configure Devpulse capabilities");
}
