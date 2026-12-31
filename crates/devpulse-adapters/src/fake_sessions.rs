use async_trait::async_trait;
use devpulse_core::*;
use std::{collections::HashMap, sync::Mutex};
use uuid::Uuid;
#[derive(Default)]
pub struct FakeSessionProvider {
    truth: Mutex<HashMap<Uuid, Vec<ProviderEvent>>>,
    sessions: Mutex<HashMap<Uuid, Vec<ProviderEvent>>>,
}
impl FakeSessionProvider {
    pub fn new() -> Self {
        Self::default()
    }
}
#[async_trait]
impl SessionProvider for FakeSessionProvider {
    fn kind(&self) -> SessionProviderKind {
        SessionProviderKind::Simulation
    }
    async fn dispatch(
        &self,
        o: SessionOperation,
        s: CodingSession,
    ) -> Result<Vec<ProviderEvent>, SessionError> {
        let mut truth = self.truth.lock().map_err(|_| SessionError::Unavailable)?;
        if let Some(e) = truth.get(&o.id) {
            return Ok(e.clone());
        }
        let mut events = vec![];
        let mut emit = |payload| {
            events.push(ProviderEvent {
                id: Uuid::new_v4(),
                session_id: s.id,
                run_id: s.run_id,
                payload,
            })
        };
        match o.kind {
            CommandKind::Start { .. } | CommandKind::Resume { .. } => {
                emit(SessionEventPayload::StateChanged {
                    state: SessionState::Running,
                    outcome: RunOutcome::None,
                });
                emit(SessionEventPayload::ApprovalAsked {
                    approval: SessionApproval {
                        id: Uuid::new_v4(),
                        project_id: s.project_id,
                        session_id: s.id,
                        run_id: s.run_id,
                        revision: 1,
                        provider_request_id: Uuid::new_v4().to_string(),
                        action: "Simulated file inspection (no command executes)".into(),
                        resources: vec!["example.txt".into()],
                        state: ApprovalState::Pending,
                        detail: None,
                    },
                });
            }
            CommandKind::Reply {
                approval_id,
                decision,
                ..
            } => {
                emit(SessionEventPayload::ApprovalResolved {
                    approval_id,
                    decision: decision.clone(),
                });
                emit(SessionEventPayload::StateChanged {
                    state: SessionState::Idle,
                    outcome: if decision == Decision::Once {
                        RunOutcome::Succeeded
                    } else {
                        RunOutcome::Denied
                    },
                })
            }
            CommandKind::Stop => emit(SessionEventPayload::StateChanged {
                state: SessionState::Interrupted,
                outcome: RunOutcome::Cancelled,
            }),
        }
        truth.insert(o.id, events.clone());
        self.sessions
            .lock()
            .map_err(|_| SessionError::Unavailable)?
            .insert(s.id, events.clone());
        Ok(events)
    }
    async fn inspect(
        &self,
        o: SessionOperation,
        _s: CodingSession,
    ) -> Result<ProviderTruth, SessionError> {
        let t = self.truth.lock().map_err(|_| SessionError::Unavailable)?;
        Ok(match t.get(&o.id) {
            Some(e) => ProviderTruth {
                status: TruthStatus::Applied,
                events: e.clone(),
            },
            None => ProviderTruth {
                status: TruthStatus::NotDispatched,
                events: vec![],
            },
        })
    }
    async fn inspect_session(&self, s: CodingSession) -> Result<ProviderTruth, SessionError> {
        let t = self
            .sessions
            .lock()
            .map_err(|_| SessionError::Unavailable)?;
        Ok(match t.get(&s.id) {
            Some(e) => ProviderTruth {
                status: TruthStatus::Applied,
                events: e.clone(),
            },
            None => ProviderTruth {
                status: TruthStatus::PermissionUnavailable,
                events: vec![],
            },
        })
    }
    fn permissions_durable(&self) -> bool {
        false
    }
}
