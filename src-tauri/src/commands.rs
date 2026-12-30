use std::path::PathBuf;

use devpulse_adapters::{CliDeploymentProvider, LocalTerraformPlanner};
use devpulse_adapters::{CliToolStatus, ProjectEnvReport, inspect_project_env, inspect_toolchain};
use devpulse_core::{
    CoreError, DeployProvider, DeploymentRecord, MonitorRecord, Project, ProjectSnapshot,
    ProviderOutcome, SnapshotDiff, TerraformCheckSummary, TerraformPreviewTarget, TerraformRun,
};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::{project_removal, runtime::AppState};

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
    let path = {
        let _dialog = state.dialogs.lock().await;
        pick_project_folder(&app, "Register a project folder").await?
    };
    let Some(path) = path else {
        return Ok(None);
    };
    state.projects.register_project(&path).await.map(Some)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn relocate_project(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<Option<Project>, CoreError> {
    let path = {
        let _dialog = state.dialogs.lock().await;
        pick_project_folder(&app, "Change project folder").await?
    };
    let Some(path) = path else {
        return Ok(None);
    };
    let _activity = state.lock_activity(project_id).await;
    let previous = state.project(project_id).await?;
    let project = state.projects.relocate_project(project_id, &path).await?;
    if previous.root_path != project.root_path {
        state.end_session_consent(&app, project_id).await;
        state.invalidate_terraform_check(&app, project_id).await;
    }
    Ok(Some(project))
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn remove_project(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<bool, CoreError> {
    let approved = {
        let _dialog = state.dialogs.lock().await;
        let project = state.project(project_id).await?;
        let (respond, confirmation) = oneshot::channel();
        app.dialog()
            .message(project_removal::question(
                &project.name,
                &readable_path(&project.root_path),
                state.sessions.has_active(project_id).await,
            ))
            .title("Remove project")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Remove project".to_owned(),
                "Keep project".to_owned(),
            ))
            .show(move |approved| {
                let _ = respond.send(approved);
            });
        confirmation.await.unwrap_or(false)
    };
    if !approved {
        return Ok(false);
    }
    let _activity = state.lock_activity(project_id).await;
    // Removal is refused below as long as a session is not known to have stopped.
    let ended = state.sessions.end_project(project_id).await;
    if ended.consent.is_err() {
        tracing::warn!("Session consent could not be withdrawn before the project's removal");
    }
    if ended.stopped.is_err() {
        tracing::warn!("Session stop could not be confirmed before the project's removal");
    }
    crate::coding_sessions::changed(&app, project_id);
    let removed = state.projects.remove_project(project_id).await;
    removed
        .map(|()| true)
        .map_err(|error| project_removal::refused(error, ended.consent.is_ok()))
}

async fn pick_project_folder(app: &AppHandle, title: &str) -> Result<Option<PathBuf>, CoreError> {
    let (respond, selection) = oneshot::channel();
    let mut picker = app.dialog().file().set_title(title);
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
    path.into_path()
        .map(Some)
        .map_err(|_| CoreError::InvalidProjectFolder)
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
        let _activity = state.lock_activity(project_id).await;
        let project = state.projects.set_project_trust(project_id, false).await?;
        state.end_session_consent(&app, project_id).await;
        state.invalidate_terraform_check(&app, project_id).await;
        return Ok(project);
    }

    let dialog = state.dialogs.lock().await;
    let project = state.project(project_id).await?;
    if project.trusted {
        return Ok(project);
    }

    let (respond, confirmation) = oneshot::channel();
    app.dialog()
        .message(format!(
            "Allow Devpulse to run project tools and configured local health checks for this folder? Review its contents first.\n\n{}",
            readable_path(&project.root_path)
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
    drop(dialog);
    let _activity = state.lock_activity(project_id).await;
    state
        .projects
        .trust_project_folder(project_id, &project.root_path)
        .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_project_agent_sharing(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<bool, CoreError> {
    let _activity = state.lock_activity(project_id).await;
    state.repository.get_project_agent_sharing(project_id).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn set_project_agent_sharing(
    state: State<'_, AppState>,
    project_id: Uuid,
    shared: bool,
) -> Result<bool, CoreError> {
    let _activity = state.lock_activity(project_id).await;
    state
        .repository
        .set_project_agent_sharing(project_id, shared)
        .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_terraform_check(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<Option<TerraformCheckSummary>, CoreError> {
    state.terraform_check(project_id).await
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
    let _activity = state.lock_activity(project_id).await;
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

#[tauri::command]
#[specta::specta]
pub(crate) async fn list_deployments(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<Vec<DeploymentRecord>, CoreError> {
    state.projects.list_deployments(project_id).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn refresh_deployments(
    state: State<'_, AppState>,
    project_id: Uuid,
    provider: Option<DeployProvider>,
) -> Result<Vec<ProviderOutcome>, CoreError> {
    let providers = provider
        .as_ref()
        .map_or(DeployProvider::ALL.as_slice(), std::slice::from_ref);
    state
        .projects
        .refresh_deployments(project_id, providers, &CliDeploymentProvider::discover())
        .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn list_monitor_history(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<Vec<MonitorRecord>, CoreError> {
    state.projects.list_monitor_history(project_id).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn check_monitors(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<u32, CoreError> {
    state.check_monitors(&app, project_id).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn list_terraform_runs(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<Vec<TerraformRun>, CoreError> {
    state.projects.list_terraform_runs(project_id).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_terraform_target(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<TerraformPreviewTarget, CoreError> {
    let _activity = state.lock_activity(project_id).await;
    state.projects.terraform_target(project_id).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn select_terraform_directory(
    state: State<'_, AppState>,
    project_id: Uuid,
    directory: String,
) -> Result<TerraformPreviewTarget, CoreError> {
    let _activity = state.lock_activity(project_id).await;
    state
        .projects
        .select_terraform_directory(project_id, &directory)
        .await
}

/// `directory` is the working directory the window showed when the user asked for the preview.
#[tauri::command]
#[specta::specta]
pub(crate) async fn preview_terraform(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    directory: String,
) -> Result<Option<TerraformRun>, CoreError> {
    let _preview = state
        .terraform_preview
        .try_lock()
        .map_err(|_| CoreError::TerraformBusy)?;
    let project = state.project(project_id).await?;
    if !project.trusted {
        return Err(CoreError::NotTrusted);
    }
    let folder = state
        .projects
        .confirm_terraform_directory(&project, &directory)
        .await?;
    let approved = {
        let _dialog = state.dialogs.lock().await;
        let (respond, confirmation) = oneshot::channel();
        app.dialog()
            .message(preview_confirmation(&directory, &folder))
            .title("Preview Terraform changes")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Run preview".to_owned(),
                "Cancel".to_owned(),
            ))
            .show(move |approved| {
                let _ = respond.send(approved);
            });
        confirmation.await.unwrap_or(false)
    };
    if !approved {
        return Ok(None);
    }

    state
        .projects
        .preview_terraform(
            project_id,
            &project.root_path,
            &directory,
            &LocalTerraformPlanner,
        )
        .await
        .map(Some)
}

fn preview_confirmation(directory: &str, folder: &std::path::Path) -> String {
    let directory = if directory.is_empty() {
        "Project root"
    } else {
        directory
    };
    format!(
        "Run Terraform plan in this directory and its selected workspace? Planning can run provider and data source code, contact configured services, and acquire a state lock. Devpulse will not apply the plan.\n\nWorking directory: {directory}\n{}",
        readable_path(folder)
    )
}

/// Windows canonical paths start with `\\?\`, which people do not recognize as their folder.
pub(crate) fn readable_path(path: &std::path::Path) -> String {
    let path = path.display().to_string();
    let Some(rest) = path.strip_prefix(r"\\?\") else {
        return path;
    };
    if let Some(share) = rest.strip_prefix(r"UNC\") {
        return format!(r"\\{share}");
    }
    if rest.as_bytes().get(1) == Some(&b':') {
        return rest.to_owned();
    }
    path
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{preview_confirmation, readable_path};

    #[test]
    fn preview_confirmation_names_the_exact_directory() {
        let message = preview_confirmation(
            "stacks/staging",
            Path::new(r"\\?\C:\work\atlas\stacks\staging"),
        );
        assert!(
            message.ends_with(
                "\n\nWorking directory: stacks/staging\nC:\\work\\atlas\\stacks\\staging"
            )
        );
        let root = preview_confirmation("", Path::new(r"C:\work\atlas"));
        assert!(root.ends_with("\n\nWorking directory: Project root\nC:\\work\\atlas"));
    }

    #[test]
    fn confirmations_name_the_folder_without_the_windows_prefix() {
        for (path, shown) in [
            (r"\\?\C:\work\atlas-api", r"C:\work\atlas-api"),
            (
                r"\\?\UNC\server\share\atlas-api",
                r"\\server\share\atlas-api",
            ),
            (r"C:\work\atlas-api", r"C:\work\atlas-api"),
            (r"\\?\Volume{0}\atlas-api", r"\\?\Volume{0}\atlas-api"),
        ] {
            assert_eq!(readable_path(Path::new(path)), shown);
        }
    }
}
