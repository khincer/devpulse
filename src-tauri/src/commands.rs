use devpulse_adapters::{CliToolStatus, ProjectEnvReport, inspect_project_env, inspect_toolchain};
use devpulse_core::{CoreError, Project, ProjectSnapshot, SnapshotDiff};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::runtime::AppState;

#[tauri::command]
#[specta::specta]
pub(crate) async fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>, CoreError> {
    state.projects.list_projects().await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn register_project(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<Project>, CoreError> {
    let _dialog = state.dialogs.lock().await;
    let (respond, selection) = oneshot::channel();
    let mut picker = app.dialog().file().set_title("Register a project folder");
    if let Some(window) = app.get_webview_window("main") {
        picker = picker.set_parent(&window);
    }
    picker.pick_folder(move |path| {
        let _ = respond.send(path);
    });
    let Some(path) = selection
        .await
        .map_err(|_| CoreError::InvalidProjectFolder)?
    else {
        return Ok(None);
    };
    let path = path
        .into_path()
        .map_err(|_| CoreError::InvalidProjectFolder)?;
    state.projects.register_project(&path).await.map(Some)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn set_project_trust(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    trusted: bool,
) -> Result<Project, CoreError> {
    if !trusted {
        return state.projects.set_project_trust(project_id, false).await;
    }

    let _dialog = state.dialogs.lock().await;
    let project = state.project(project_id).await?;
    if project.trusted {
        return Ok(project);
    }

    let (respond, confirmation) = oneshot::channel();
    app.dialog()
        .message(format!(
            "Allow Devpulse to run project tools in this folder? Review the folder and its contents first.\n\n{}",
            project.root_path.display()
        ))
        .title("Trust this project folder")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Trust folder".to_owned(),
            "Keep untrusted".to_owned(),
        ))
        .show(move |approved| {
            let _ = respond.send(approved);
        });
    if !confirmation.await.unwrap_or(false) {
        return state.project(project_id).await;
    }
    state.projects.set_project_trust(project_id, true).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn capture_snapshot(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<ProjectSnapshot, CoreError> {
    state.capture(&app, project_id).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn list_snapshots(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<Vec<ProjectSnapshot>, CoreError> {
    state.projects.list_snapshots(project_id).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn compare_snapshots(
    state: State<'_, AppState>,
    project_id: Uuid,
    previous_id: Uuid,
    current_id: Uuid,
) -> Result<Option<SnapshotDiff>, CoreError> {
    let snapshots = state.projects.list_snapshots(project_id).await?;
    let previous = snapshots.iter().find(|snapshot| snapshot.id == previous_id);
    let current = snapshots.iter().find(|snapshot| snapshot.id == current_id);
    Ok(current
        .zip(previous)
        .and_then(|(current, previous)| current.diff_from(previous)))
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn list_toolchain() -> Result<Vec<CliToolStatus>, CoreError> {
    Ok(inspect_toolchain().await)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn inspect_environment(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<ProjectEnvReport, CoreError> {
    let project = state.project(project_id).await?;
    inspect_project_env(&project.root_path).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn refresh_all(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<u32, CoreError> {
    state.refresh_all(&app).await
}
