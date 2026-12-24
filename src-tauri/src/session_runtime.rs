use std::sync::Weak;

use devpulse_core::{
    CommandKind, RunReport, SessionError, SessionProvider, SessionRepository, SessionService,
    SessionState,
};
use tokio::sync::mpsc;
use uuid::Uuid;

pub(crate) fn can_quit(states: impl IntoIterator<Item = SessionState>) -> bool {
    states.into_iter().all(|state| state.is_settled())
}

/// Asks every unsettled session this service runs in a project to stop. One failure does not leave the
/// others running; the last failure is reported so callers never claim a clean stop.
pub(crate) async fn stop_active<R: SessionRepository, P: SessionProvider>(
    sessions: &SessionService<R, P>,
    project_id: Uuid,
) -> Result<(), SessionError> {
    let mut result = Ok(());
    for session in sessions.repository.list_sessions(project_id, None).await? {
        if session.state.is_settled() || session.provider != sessions.provider.kind() {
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

/// Records what running sessions report until the service is dropped. Each report waits for
/// its own session only, so a slow one cannot delay the others.
pub(crate) async fn record_reports<R, P>(
    sessions: Weak<SessionService<R, P>>,
    mut reports: mpsc::Receiver<RunReport>,
    changed: impl Fn(Uuid) + Clone + Send + 'static,
) where
    R: SessionRepository + 'static,
    P: SessionProvider + 'static,
{
    while let Some(report) = reports.recv().await {
        let Some(sessions) = sessions.upgrade() else {
            return;
        };
        let changed = changed.clone();
        tokio::spawn(async move {
            let now = chrono::Utc::now().to_rfc3339();
            let result = sessions
                .ingest(report.session_id, report.run_id, report.events, now)
                .await;
            if result == Err(SessionError::Storage) {
                tracing::warn!(
                    "A session's activity could not be saved; its state may be outdated"
                );
            }
            changed(report.project_id);
            let _ = report.recorded.send(result);
        });
    }
}
