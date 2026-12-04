use devpulse_core::CoreError;
use tauri::State;
use uuid::Uuid;

use crate::runtime::AppState;

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_project_note(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<Option<String>, CoreError> {
    state.note_repository.get_project_note(project_id).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn save_project_note(
    state: State<'_, AppState>,
    project_id: Uuid,
    text: String,
) -> Result<Option<String>, CoreError> {
    state
        .note_repository
        .save_project_note(project_id, &text)
        .await
}
