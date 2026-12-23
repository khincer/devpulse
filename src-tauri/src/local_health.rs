use devpulse_adapters::LocalMonitorProbe;
use devpulse_core::CoreError;
use tauri::State;
use uuid::Uuid;

use crate::runtime::AppState;

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_local_health(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<Option<String>, CoreError> {
    let _activity = state.lock_activity(project_id).await;
    let project = state.project(project_id).await?;
    if !project.trusted {
        return Err(CoreError::NotTrusted);
    }
    tokio::task::spawn_blocking(move || LocalMonitorProbe::local_health_url(&project.root_path))
        .await
        .map_err(|_| CoreError::InvalidMonitorConfig)?
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn set_local_health(
    state: State<'_, AppState>,
    project_id: Uuid,
    url: String,
    expected_url: Option<String>,
) -> Result<(), CoreError> {
    let _activity = state.lock_activity(project_id).await;
    let project = state.project(project_id).await?;
    if !project.trusted {
        return Err(CoreError::NotTrusted);
    }
    tokio::task::spawn_blocking(move || {
        LocalMonitorProbe::save_local_health_url(&project.root_path, &url, expected_url.as_deref())
    })
    .await
    .map_err(|_| CoreError::InvalidMonitorConfig)?
}
