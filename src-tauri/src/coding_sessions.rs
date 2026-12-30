use crate::runtime::AppState;
use devpulse_core::*;
use tauri::{AppHandle, State};
use tauri_specta::Event;
use uuid::Uuid;
#[derive(Clone, serde::Serialize, specta::Type, Event)]
pub(crate) struct SessionsChanged {
    pub project_id: Option<Uuid>,
}
pub(crate) fn changed(app: &AppHandle, p: Uuid) {
    let _ = (SessionsChanged {
        project_id: Some(p),
    })
    .emit(app);
}
fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn get_session_grant(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<Option<SessionGrant>, SessionError> {
    state
        .repository
        .grant(project_id, SessionProviderKind::Simulation)
        .await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn set_session_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    enabled: bool,
) -> Result<Option<SessionGrant>, SessionError> {
    let _gate = state.lock_activity(project_id).await;
    let project = state
        .project(project_id)
        .await
        .map_err(|_| SessionError::NotFound)?;
    let grant = state
        .repository
        .set_grant(
            project_id,
            SessionProviderKind::Simulation,
            enabled,
            project.root_path.to_string_lossy().into_owned(),
            // The simulation has no disclosure.
            0,
        )
        .await?;
    let stopped = if enabled {
        Ok(())
    } else {
        crate::session_runtime::stop_active(&state.sessions, project_id).await
    };
    // Consent has changed even when a stop could not be confirmed.
    changed(&app, project_id);
    stopped.map(|()| grant)
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn list_coding_sessions(
    state: State<'_, AppState>,
    project_id: Uuid,
    task_id: Option<Uuid>,
) -> Result<Vec<CodingSession>, SessionError> {
    state.repository.list_sessions(project_id, task_id).await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn link_task_session(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    task_id: Uuid,
    session_id: Uuid,
) -> Result<(), SessionError> {
    let _gate = state.lock_activity(project_id).await;
    state
        .repository
        .link_task(project_id, task_id, session_id)
        .await?;
    changed(&app, project_id);
    Ok(())
}
/// Runs without the project activity gate, so neither a stop nor a consent change waits
/// for a provider call. Consent, folder and session state are checked again in the
/// transactions that record and claim a command.
async fn execute(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    task: Option<Uuid>,
    session: Option<Uuid>,
    key: Uuid,
    kind: CommandKind,
) -> Result<CodingSession, SessionError> {
    // Announced before the provider answers, so a slow start can already be seen and stopped.
    let recorded = || changed(&app, project_id);
    let result = state
        .sessions
        .execute_observed(project_id, task, session, key, kind, now(), recorded)
        .await;
    changed(&app, project_id);
    result
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn start_simulated_session(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    task_id: Uuid,
    key: Uuid,
    prompt: String,
) -> Result<CodingSession, SessionError> {
    execute(
        app,
        state,
        project_id,
        Some(task_id),
        None,
        key,
        CommandKind::Start { prompt },
    )
    .await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn resume_simulated_session(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    session_id: Uuid,
    key: Uuid,
    prompt: String,
) -> Result<CodingSession, SessionError> {
    execute(
        app,
        state,
        project_id,
        None,
        Some(session_id),
        key,
        CommandKind::Resume { prompt },
    )
    .await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn stop_coding_session(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    session_id: Uuid,
    key: Uuid,
) -> Result<CodingSession, SessionError> {
    execute(
        app,
        state,
        project_id,
        None,
        Some(session_id),
        key,
        CommandKind::Stop,
    )
    .await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn get_session_snapshot(
    state: State<'_, AppState>,
    project_id: Uuid,
    session_id: Uuid,
) -> Result<SessionSnapshot, SessionError> {
    state.repository.snapshot(project_id, session_id).await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn get_session_events(
    state: State<'_, AppState>,
    project_id: Uuid,
    cursor: SessionCursor,
    limit: u32,
) -> Result<SessionPage, SessionError> {
    state.repository.page(project_id, cursor, limit).await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn get_session_prompts(
    state: State<'_, AppState>,
    project_id: Uuid,
    session_id: Uuid,
    after: Option<Uuid>,
    limit: u32,
) -> Result<SessionPromptPage, SessionError> {
    state
        .repository
        .prompts(project_id, session_id, after, limit)
        .await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn list_session_titles(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<Vec<SessionTitle>, SessionError> {
    state.repository.titles(project_id).await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn list_session_approvals(
    state: State<'_, AppState>,
) -> Result<Vec<SessionApproval>, SessionError> {
    state.sessions.ensure_recovered(now()).await?;
    state.repository.list_approvals().await
}
#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn reply_session_approval(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    session_id: Uuid,
    approval_id: Uuid,
    expected_revision: i32,
    key: Uuid,
    decision: Decision,
) -> Result<CodingSession, SessionError> {
    execute(
        app,
        state,
        project_id,
        None,
        Some(session_id),
        key,
        CommandKind::Reply {
            approval_id,
            expected_revision,
            decision,
        },
    )
    .await
}
