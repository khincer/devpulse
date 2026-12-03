mod commands;
mod runtime;
mod tray;

use std::{
    error::Error,
    path::{Path, PathBuf},
};

use tauri::{Manager, WindowEvent, Wry};
use tauri_specta::{Builder, ErrorHandlingMode, collect_commands, collect_events};

use crate::{commands::*, runtime::AppState};

fn api() -> Builder<Wry> {
    Builder::new()
        .error_handling(ErrorHandlingMode::Result)
        .commands(collect_commands![
            list_projects,
            register_project,
            set_project_trust,
            capture_snapshot,
            list_snapshots,
            compare_snapshots,
            list_toolchain,
            inspect_environment,
            refresh_all,
            list_deployments,
            refresh_deployments,
            list_monitor_history,
            check_monitors,
            list_terraform_runs,
            preview_terraform,
        ])
        .events(collect_events![
            runtime::SnapshotCaptured,
            runtime::MonitorsChecked
        ])
}

fn bindings_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/bindings.ts")
}

pub fn export_bindings(destination: Option<&Path>) -> Result<(), Box<dyn Error>> {
    let default_path = bindings_path();
    let path = destination.unwrap_or(&default_path);
    api().export(specta_typescript::Typescript::default(), path)?;
    Ok(())
}

pub fn run() -> tauri::Result<()> {
    let api = api();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            tray::show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(api.invoke_handler())
        .setup(move |app| {
            let data_dir = runtime::data_directory(app.handle())?;
            let state = tauri::async_runtime::block_on(AppState::new(&data_dir))?;
            app.manage(state);
            api.mount_events(app);
            tray::install(app.handle())?;
            runtime::start_scheduler(app.handle().clone());
            tracing::info!("Devpulse started");
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }

            if let WindowEvent::CloseRequested { api, .. } = event
                && window.hide().is_ok()
            {
                api.prevent_close();
            }
        })
        .run(tauri::generate_context!())
}
