use crate::{
    claude_readiness::ClaudeReadiness, commands::readable_path, hidden_text::is_hidden,
    runtime::AppState, session_hub::Target,
};
use devpulse_core::*;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_specta::Event;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;
#[derive(Clone, serde::Serialize, specta::Type, Event)]
pub(crate) struct SessionsChanged {
    pub project_id: Option<Uuid>,
}
/// Takes the changes that [`crate::session_runtime::forward_changes`] passes on.
struct ChangeFeed(mpsc::UnboundedSender<Uuid>);

/// Tells the window, soon but not each time, that sessions of a project changed.
pub(crate) fn changed(app: &AppHandle, p: Uuid) {
    if let Some(feed) = app.try_state::<ChangeFeed>() {
        let _ = feed.0.send(p);
    }
}
/// Tells the window that sessions of projects that are not known here changed.
pub(crate) fn any_changed(app: &AppHandle) {
    let _ = (SessionsChanged { project_id: None }).emit(app);
}
/// Before the first command, because nothing hears of a change without it.
pub(crate) fn start_change_feed(app: &AppHandle) {
    let (sender, changes) = mpsc::unbounded_channel();
    app.manage(ChangeFeed(sender));
    let app = app.clone();
    tauri::async_runtime::spawn(crate::session_runtime::forward_changes(
        changes,
        move |project| {
            let project_id = Some(project);
            let _ = SessionsChanged { project_id }.emit(&app);
        },
    ));
}
/// Text that a run is still writing. It replaces the draft before it and is never stored.
#[derive(Clone, serde::Serialize, specta::Type, Event)]
pub(crate) struct SessionDraft {
    pub session_id: Uuid,
    pub run_id: Uuid,
    pub message_id: String,
    pub text: String,
}
#[cfg(windows)]
pub(crate) fn show_draft(app: &AppHandle, draft: crate::run_output::RunDraft) {
    let _ = (SessionDraft {
        session_id: draft.session_id,
        run_id: draft.run_id,
        message_id: draft.message_id,
        text: draft.text,
    })
    .emit(app);
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn get_claude_readiness(app: AppHandle) -> ClaudeReadiness {
    app.state::<AppState>().sessions.readiness().await
}
/// Fails with `DisclosureOutdated` if the user agreed to other terms than the current ones.
#[tauri::command]
#[specta::specta]
pub(crate) async fn get_session_grant(
    state: State<'_, AppState>,
    project_id: Uuid,
    provider: SessionProviderKind,
) -> Result<Option<SessionGrant>, SessionError> {
    let consent = state.repository.grant(project_id, provider).await?;
    if consent.is_none()
        && state
            .repository
            .consent_is_outdated(project_id, provider)
            .await?
    {
        return Err(SessionError::DisclosureOutdated);
    }
    Ok(consent)
}
/// What Devpulse asks before a provider may work in a project, if it needs to be asked. In a
/// native dialog, because the window could be made to give consent by itself.
fn consent_question(provider: SessionProviderKind, project: &Project) -> Option<String> {
    provider.required_disclosure()?;
    // The name must not be able to look like the text around it.
    let name = project
        .name
        .chars()
        .filter(|c| !c.is_whitespace() || *c == ' ');
    let mut name: Vec<char> = name.filter(|c| !is_hidden(*c)).collect();
    if name.len() > NAME_LIMIT {
        name.truncate(NAME_LIMIT - 1);
        name.push('…');
    }
    let name: String = name.into_iter().collect();
    let folder = readable_path(&project.root_path);
    Some(format!(
        "Allow Claude to work in this project? It can read the files in this folder and send them to Anthropic.\n\nProject: {name}\nFolder: {folder}"
    ))
}
/// How much of a project's name [`consent_question`] shows.
const NAME_LIMIT: usize = 100;

async fn confirm(app: &AppHandle, question: String) -> bool {
    let (respond, confirmation) = oneshot::channel();
    app.dialog()
        .message(question)
        .title("Allow Claude in this project")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Allow Claude".to_owned(),
            "Cancel".to_owned(),
        ))
        .show(move |approved| {
            let _ = respond.send(approved);
        });
    confirmation.await.unwrap_or(false)
}
/// Returns the consent that counts now, so `None` means not enabled.
#[tauri::command]
#[specta::specta]
pub(crate) async fn set_session_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    provider: SessionProviderKind,
    enabled: bool,
    disclosure_version: u32,
) -> Result<Option<SessionGrant>, SessionError> {
    let consent = if enabled {
        let confirmed = async {
            let dialog = state.dialogs.lock().await;
            let project = state.project(project_id).await;
            let project = project.map_err(|_| SessionError::NotFound)?;
            if let Some(question) = consent_question(provider, &project)
                && !confirm(&app, question).await
            {
                return Ok(None);
            }
            drop(dialog);
            let root = project.root_path.to_string_lossy().into_owned();
            // Only now, so that an open dialog holds up nothing else in the project.
            Ok(Some((root, state.lock_activity(project_id).await)))
        };
        let version = disclosure_version.into();
        let hub = &state.sessions;
        hub.enable(project_id, provider, version, confirmed).await
    } else {
        let _gate = state.lock_activity(project_id).await;
        let withdrawn = state.sessions.disable(project_id, provider).await;
        withdrawn.map(|()| None)
    };
    // Consent has changed even when a stop could not be confirmed.
    changed(&app, project_id);
    consent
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
    target: Target,
    key: Uuid,
    kind: CommandKind,
) -> Result<CodingSession, SessionError> {
    // Announced before the provider answers, so a slow start can already be seen and stopped.
    let recorded = || changed(&app, project_id);
    let result = state
        .sessions
        .execute(project_id, target, key, kind, recorded)
        .await;
    changed(&app, project_id);
    result
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn start_coding_session(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    task_id: Uuid,
    provider: SessionProviderKind,
    key: Uuid,
    prompt: String,
) -> Result<CodingSession, SessionError> {
    let target = Target::New { provider, task_id };
    let kind = CommandKind::Start { prompt };
    execute(app, state, project_id, target, key, kind).await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn resume_coding_session(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    session_id: Uuid,
    key: Uuid,
    prompt: String,
) -> Result<CodingSession, SessionError> {
    let target = Target::Session(session_id);
    let kind = CommandKind::Resume { prompt };
    execute(app, state, project_id, target, key, kind).await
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
    let target = Target::Session(session_id);
    execute(app, state, project_id, target, key, CommandKind::Stop).await
}
#[tauri::command]
#[specta::specta]
pub(crate) async fn delete_coding_session(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: Uuid,
    session_id: Uuid,
) -> Result<(), SessionError> {
    let result = state.sessions.delete(project_id, session_id).await;
    changed(&app, project_id);
    result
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
    state.sessions.approvals().await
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
) -> Result<ReplyOutcome, SessionError> {
    let recorded = || changed(&app, project_id);
    let result = state
        .sessions
        .reply(
            project_id,
            session_id,
            approval_id,
            expected_revision,
            key,
            decision,
            recorded,
        )
        .await;
    changed(&app, project_id);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> Project {
        Project {
            id: Uuid::nil(),
            name: name.into(),
            root_path: r"\\?\D:\work\atlas".into(),
            trusted: true,
        }
    }

    #[test]
    fn the_consent_question_names_the_project_and_its_folder() {
        let question = consent_question(SessionProviderKind::Claude, &project("Atlas"));
        assert!(
            question
                .unwrap()
                .ends_with("\n\nProject: Atlas\nFolder: D:\\work\\atlas")
        );
    }

    #[test]
    fn a_project_name_cannot_imitate_the_rest_of_the_question() {
        let name = format!(
            "At\u{202e}las\r\nFolder: C:\\safe\u{2028}{}",
            "x".repeat(200)
        );
        let question = consent_question(SessionProviderKind::Claude, &project(&name)).unwrap();
        assert_eq!(question.lines().count(), 4);
        assert!(question.contains("Project: AtlasFolder: C:\\safexx"));
        assert!(question.contains("x…\nFolder: D:"));
        assert!(!question.contains(['\u{202e}', '\u{2028}', '\r']));
        assert!(question.chars().count() < 350);
    }

    #[test]
    fn the_simulation_needs_no_question() {
        let question = consent_question(SessionProviderKind::Simulation, &project("Atlas"));
        assert_eq!(question, None);
    }
}
