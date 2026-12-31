mod activity;
mod activity_gate;
#[cfg(windows)]
pub mod agent_ipc;
#[cfg(windows)]
pub mod agent_mcp;
#[cfg(windows)]
pub mod agent_status;
#[cfg(windows)]
pub mod approval_ipc;
#[cfg(windows)]
pub mod approval_mcp;
#[cfg(windows)]
pub mod approval_request;
#[cfg(windows)]
pub mod claude_cli;
#[cfg(windows)]
pub mod claude_policy;
#[cfg(windows)]
pub mod claude_provider;
pub mod claude_readiness;
mod codex_connection;
mod coding_sessions;
mod commands;
mod git_history;
mod hidden_text;
mod local_health;
#[cfg(windows)]
pub mod process_job;
mod project_notes;
mod project_planning;
mod project_removal;
mod pull_requests;
mod reminder_dispatch;
#[cfg(windows)]
mod run_approvals;
#[cfg(windows)]
pub mod run_output;
#[cfg(windows)]
pub mod run_pace;
pub mod run_slots;
#[cfg(windows)]
pub mod run_stream;
#[cfg(windows)]
pub mod run_supervisor;
mod runtime;
pub mod session_hub;
mod session_runtime;
#[cfg(windows)]
pub mod simulated_provider;
mod startup;
mod terraform_check;
mod terraform_topology;
mod tray;

use std::{
    error::Error,
    path::{Path, PathBuf},
};

use tauri::{Manager, WindowEvent, Wry};
use tauri_specta::{Builder, ErrorHandlingMode, collect_commands, collect_events};

use crate::{activity::*, project_notes::*};
use crate::{commands::*, runtime::AppState};

fn api() -> Builder<Wry> {
    Builder::new()
        .error_handling(ErrorHandlingMode::Result)
        .commands(collect_commands![
            list_projects,
            register_project,
            relocate_project,
            remove_project,
            set_project_trust,
            get_project_agent_sharing,
            set_project_agent_sharing,
            capture_snapshot,
            list_snapshots,
            compare_snapshots,
            git_history::get_git_history,
            git_history::get_git_commit_activity,
            git_history::get_git_changes,
            pull_requests::list_open_pull_requests,
            pull_requests::open_pull_request,
            coding_sessions::get_claude_readiness,
            coding_sessions::get_session_grant,
            coding_sessions::set_session_enabled,
            coding_sessions::list_coding_sessions,
            coding_sessions::link_task_session,
            coding_sessions::start_coding_session,
            coding_sessions::resume_coding_session,
            coding_sessions::stop_coding_session,
            coding_sessions::delete_coding_session,
            coding_sessions::get_session_snapshot,
            coding_sessions::get_session_events,
            coding_sessions::get_session_prompts,
            coding_sessions::list_session_titles,
            coding_sessions::list_session_approvals,
            coding_sessions::reply_session_approval,
            project_planning::get_project_plan,
            project_planning::save_project_task,
            project_planning::delete_project_task,
            project_planning::save_project_milestone,
            project_planning::delete_project_milestone,
            project_planning::list_reminder_inbox,
            project_planning::dismiss_reminder,
            project_planning::snooze_reminder,
            get_project_note,
            save_project_note,
            list_toolchain,
            inspect_environment,
            refresh_all,
            list_deployments,
            refresh_deployments,
            get_project_activity,
            get_actions_run_detail,
            startup::get_startup_state,
            startup::set_startup_enabled,
            list_monitor_history,
            check_monitors,
            local_health::get_local_health,
            local_health::set_local_health,
            list_terraform_runs,
            get_terraform_target,
            select_terraform_directory,
            preview_terraform,
            terraform_topology::list_terraform_modules,
            terraform_topology::get_terraform_topology,
            get_terraform_check,
            codex_connection::get_codex_connection,
            codex_connection::connect_codex,
            codex_connection::disconnect_codex,
        ])
        .events(collect_events![
            coding_sessions::SessionsChanged,
            coding_sessions::SessionDraft,
            runtime::PlanningChanged,
            runtime::SnapshotCaptured,
            runtime::MonitorsChecked,
            runtime::TerraformCheckChanged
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
    let show_on_launch = startup::opens_main_window(std::env::args_os());
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _| {
            if startup::opens_main_window(argv) {
                tray::show_main_window(app);
            }
        }))
        .plugin(tauri_plugin_dialog::init());
    builder
        .invoke_handler(api.invoke_handler())
        .setup(move |app| {
            let data_dir = runtime::data_directory(app.handle())?;
            let (state, streams) = tauri::async_runtime::block_on(AppState::new(&data_dir))?;
            crate::coding_sessions::start_change_feed(app.handle());
            app.manage(state);
            runtime::start_session_streams(app.handle(), streams);
            api.mount_events(app);
            tray::install(app.handle())?;
            if show_on_launch {
                tray::show_main_window(app.handle());
            }
            runtime::start_scheduler(app.handle().clone());
            #[cfg(windows)]
            runtime::start_agent_bridge(app.handle());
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
        .build(tauri::generate_context!())?
        .run(|_app, _event| {
            #[cfg(windows)]
            if let tauri::RunEvent::Exit = _event {
                runtime::stop_agent_bridge(_app);
            }
        });
    Ok(())
}
