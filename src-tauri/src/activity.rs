use devpulse_core::{ActionsRunDetail, ActivitySnapshot, CoreError, Project, ProviderError};
use tauri::{State, WebviewWindow};
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

use crate::runtime::AppState;

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_project_activity(
    window: WebviewWindow,
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<ActivitySnapshot, CoreError> {
    let (_active, project) = acquire(&window, &state, project_id).await?;
    let can_read = || visible_workspace(&window);
    let result = devpulse_adapters::get_project_activity(&project, &can_read).await;
    finish(&window, &state, project_id, result).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_actions_run_detail(
    window: WebviewWindow,
    state: State<'_, AppState>,
    project_id: Uuid,
    run_id: String,
    attempt: u32,
) -> Result<ActionsRunDetail, CoreError> {
    let (_active, project) = acquire(&window, &state, project_id).await?;
    let can_read = || visible_workspace(&window);
    let result =
        devpulse_adapters::get_actions_run_detail(&project, &run_id, attempt, &can_read).await;
    finish(&window, &state, project_id, result).await
}

async fn acquire(
    window: &WebviewWindow,
    state: &AppState,
    project_id: Uuid,
) -> Result<(OwnedMutexGuard<()>, Project), CoreError> {
    let active = state.lock_activity(project_id).await;
    let project = state.project(project_id).await?;
    if !project.trusted {
        return Err(CoreError::NotTrusted);
    }
    if !visible_workspace(window) {
        return Err(CoreError::ActivityUnavailable);
    }
    Ok((active, project))
}

async fn finish<T>(
    window: &WebviewWindow,
    state: &AppState,
    project_id: Uuid,
    result: Result<T, ProviderError>,
) -> Result<T, CoreError> {
    if !state.project(project_id).await?.trusted {
        return Err(CoreError::NotTrusted);
    }
    if !visible_workspace(window) {
        return Err(CoreError::ActivityUnavailable);
    }
    result.map_err(activity_error)
}

/// Keeps "nothing to read yet" apart from a read that failed.
fn activity_error(error: ProviderError) -> CoreError {
    match error {
        ProviderError::NotConfigured => CoreError::ActivityNotConfigured,
        _ => CoreError::ActivityUnavailable,
    }
}

fn visible_workspace(window: &WebviewWindow) -> bool {
    window.label() == "main"
        && window.is_visible().unwrap_or(false)
        && !window.is_minimized().unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_missing_configuration_is_reported_as_not_configured() {
        assert_eq!(
            activity_error(ProviderError::NotConfigured),
            CoreError::ActivityNotConfigured
        );
        for error in [
            ProviderError::CliNotFound,
            ProviderError::AuthRequired,
            ProviderError::RequestFailed,
            ProviderError::InvalidResponse,
            ProviderError::TimedOut,
        ] {
            assert_eq!(activity_error(error), CoreError::ActivityUnavailable);
        }
    }
}
