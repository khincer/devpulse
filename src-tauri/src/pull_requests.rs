use devpulse_core::{CoreError, PullRequestCursor, PullRequestPage};
use tauri::State;
use uuid::Uuid;

use crate::runtime::AppState;

#[tauri::command]
#[specta::specta]
pub(crate) async fn list_open_pull_requests(
    state: State<'_, AppState>,
    project_id: Uuid,
    cursor: Option<PullRequestCursor>,
) -> Result<PullRequestPage, CoreError> {
    let _active = state.lock_activity(project_id).await;
    let project = state.project(project_id).await?;
    if !project.trusted {
        return Err(CoreError::NotTrusted);
    }
    Ok(devpulse_adapters::list_open_pull_requests(&project, cursor.as_ref()).await)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn open_pull_request(
    state: State<'_, AppState>,
    project_id: Uuid,
    number: u32,
    expected_url: String,
) -> Result<(), CoreError> {
    let _active = state.lock_activity(project_id).await;
    let project = state.project(project_id).await?;
    if !project.trusted {
        return Err(CoreError::NotTrusted);
    }
    let url = devpulse_adapters::pull_request_url(&project, number, &expected_url)
        .await
        .map_err(|_| CoreError::ActivityUnavailable)?;
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|_| CoreError::ActivityUnavailable)
}
