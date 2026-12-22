use devpulse_core::{
    CommandKind, SessionError, SessionProvider, SessionRepository, SessionService, SessionState,
};
use uuid::Uuid;

pub(crate) fn can_quit(states: impl IntoIterator<Item = SessionState>) -> bool {
    states.into_iter().all(|state| state.is_settled())
}

/// Asks every unsettled session in a project to stop. One failure does not leave the
/// others running; the last failure is reported so callers never claim a clean stop.
pub(crate) async fn stop_active<R: SessionRepository, P: SessionProvider>(
    sessions: &SessionService<R, P>,
    project_id: Uuid,
) -> Result<(), SessionError> {
    let mut result = Ok(());
    for session in sessions.repository.list_sessions(project_id, None).await? {
        if session.state.is_settled() {
            continue;
        }
        let stopped = sessions
            .execute(
                project_id,
                None,
                Some(session.id),
                Uuid::new_v4(),
                CommandKind::Stop,
                chrono::Utc::now().to_rfc3339(),
            )
            .await;
        if let Err(error) = stopped {
            result = Err(error);
        }
    }
    result
}
