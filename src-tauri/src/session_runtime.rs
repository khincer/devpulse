use std::{collections::VecDeque, sync::Weak, time::Duration};

use devpulse_core::{
    CommandKind, RunReport, SessionError, SessionProvider, SessionRepository, SessionService,
    SessionState,
};
use tokio::{
    select,
    sync::mpsc,
    time::{MissedTickBehavior, interval},
};
use uuid::Uuid;

/// Between two drafts, so that a window gets at most ten each second.
const DRAFT_INTERVAL: Duration = Duration::from_millis(100);

pub(crate) fn can_quit(states: impl IntoIterator<Item = SessionState>) -> bool {
    states.into_iter().all(|state| state.is_settled())
}

/// Asks every unsettled session this service runs in a project to stop. One failure does not leave the
/// others running; the last failure is reported so callers never claim a clean stop.
pub(crate) async fn stop_active<R: SessionRepository, P: SessionProvider>(
    sessions: &SessionService<R, P>,
    project_id: Uuid,
) -> Result<(), SessionError> {
    let provider = sessions.provider.kind();
    let active = sessions
        .repository
        .active_sessions(provider, Some(project_id))
        .await?;
    // One that cannot be read may still be running.
    let mut result = match active.unreadable {
        0 => Ok(()),
        _ => Err(SessionError::Storage),
    };
    for session in active.sessions {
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

/// Passes on text that is still being written, until nothing can send any more. A newer draft
/// replaces a waiting one of the same session.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) async fn forward_drafts<D>(
    mut drafts: mpsc::Receiver<D>,
    session: impl Fn(&D) -> Uuid,
    show: impl Fn(D),
) {
    let mut pace = interval(DRAFT_INTERVAL);
    pace.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut waiting: VecDeque<D> = VecDeque::new();
    loop {
        select! {
            _ = pace.tick(), if !waiting.is_empty() => {
                waiting.pop_front().into_iter().for_each(&show);
            }
            draft = drafts.recv() => {
                let Some(draft) = draft else { return };
                let same = |other: &&mut D| session(other) == session(&draft);
                match waiting.iter_mut().find(same) {
                    Some(older) => *older = draft,
                    None => waiting.push_back(draft),
                }
            }
        }
    }
}
