use devpulse_adapters::GitInspector;
use devpulse_core::{CoreError, GitChanges, GitCommitActivity, GitHistoryCursor, GitHistoryPage};
use tauri::State;
use uuid::Uuid;

use crate::runtime::AppState;

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_git_history(
    state: State<'_, AppState>,
    project_id: Uuid,
    cursor: Option<GitHistoryCursor>,
) -> Result<GitHistoryPage, CoreError> {
    let _activity = state.lock_activity(project_id).await;
    let project = state.project(project_id).await?;
    if !project.trusted {
        return Err(CoreError::NotTrusted);
    }
    GitInspector::discover()
        .history(&project.root_path, cursor)
        .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_git_commit_activity(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<GitCommitActivity, CoreError> {
    // Counting reads the whole history, so it lets shorter reads of the project go first.
    let state = state.inner();
    state
        .activity
        .run_yielding(project_id, || async move {
            let project = state.project(project_id).await?;
            if !project.trusted {
                return Err(CoreError::NotTrusted);
            }
            GitInspector::discover()
                .commit_activity(&project.root_path)
                .await
        })
        .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_git_changes(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<GitChanges, CoreError> {
    let _activity = state.lock_activity(project_id).await;
    let project = state.project(project_id).await?;
    if !project.trusted {
        return Err(CoreError::NotTrusted);
    }
    GitInspector::discover().changes(&project.root_path).await
}
