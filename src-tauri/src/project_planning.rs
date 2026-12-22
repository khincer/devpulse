use crate::runtime::{AppState, PlanningChanged};
use devpulse_core::{
    MilestoneInput, PlanningError, PlanningRepository, ProjectMilestone, ProjectPlan, ProjectTask,
    ReminderInput, ReminderOccurrence, TaskInput,
};
use tauri::{AppHandle, State};
use tauri_specta::Event;
use uuid::Uuid;
fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}
fn changed(app: &AppHandle, project_id: Option<Uuid>) {
    if (PlanningChanged { project_id }).emit(app).is_err() {
        tracing::warn!("Planning update persisted but window event failed");
    }
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn get_project_plan(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<ProjectPlan, PlanningError> {
    state.repository.get_project_plan(project_id).await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn save_project_task(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    id: Option<Uuid>,
    expected_revision: Option<i32>,
    input: TaskInput,
) -> Result<ProjectTask, PlanningError> {
    let result = state
        .repository
        .save_project_task(project_id, id, expected_revision, input, now())
        .await?;
    changed(&app, Some(project_id));
    Ok(result)
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn delete_project_task(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    id: Uuid,
    expected_revision: i32,
) -> Result<(), PlanningError> {
    state
        .repository
        .delete_project_task(project_id, id, expected_revision)
        .await?;
    changed(&app, Some(project_id));
    Ok(())
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn save_project_milestone(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    id: Option<Uuid>,
    expected_revision: Option<i32>,
    input: MilestoneInput,
) -> Result<ProjectMilestone, PlanningError> {
    let result = state
        .repository
        .save_project_milestone(project_id, id, expected_revision, input)
        .await?;
    changed(&app, Some(project_id));
    Ok(result)
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn delete_project_milestone(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    id: Uuid,
    expected_revision: i32,
) -> Result<(), PlanningError> {
    state
        .repository
        .delete_project_milestone(project_id, id, expected_revision)
        .await?;
    changed(&app, Some(project_id));
    Ok(())
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn list_reminder_inbox(
    state: State<'_, AppState>,
) -> Result<Vec<ReminderOccurrence>, PlanningError> {
    state.repository.list_reminder_inbox().await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn dismiss_reminder(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Uuid,
) -> Result<(), PlanningError> {
    state.repository.dismiss_reminder(id, now()).await?;
    changed(&app, None);
    Ok(())
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn snooze_reminder(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Uuid,
    input: ReminderInput,
) -> Result<ProjectTask, PlanningError> {
    let task = state.repository.snooze_reminder(id, input, now()).await?;
    changed(&app, Some(task.project_id));
    Ok(task)
}
