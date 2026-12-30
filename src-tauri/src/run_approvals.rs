//! Asks the user about each request of a run, one at a time, and passes the decisions on. Every
//! doubt is a denial.
use std::{
    collections::HashSet,
    sync::{Arc, atomic::Ordering},
};

use devpulse_core::*;
use tokio::{
    io::AsyncReadExt, net::windows::named_pipe::NamedPipeServer, sync::oneshot, time::sleep,
};
use uuid::Uuid;

use crate::{
    approval_ipc::{Answer, answer, receive},
    run_supervisor::{Run, RunAdapter, Supervisor, lock, state},
};

/// The one request that waits for the user. Whoever takes it decides how it ends.
pub(crate) struct Pending {
    approval_id: Uuid,
    decide: oneshot::Sender<(Decision, oneshot::Sender<bool>)>,
}

/// Ends the run if approvals stop being served while its processes still live.
struct Serving<'a>(&'a Run);

impl Drop for Serving<'_> {
    fn drop(&mut self) {
        if !*self.0.over.borrow() {
            self.0.uncertain.store(true, Ordering::Release);
            self.0.job.terminate();
        }
    }
}

impl Run {
    fn take_pending(&self, approval_id: Uuid) -> Option<Pending> {
        lock(&self.pending).take_if(|pending| pending.approval_id == approval_id)
    }
}

impl<A: RunAdapter> Supervisor<A> {
    /// Succeeds only once the helper confirmed that it read the decision.
    pub(crate) async fn deliver(
        &self,
        run: &Run,
        approval_id: Uuid,
        decision: Decision,
    ) -> Result<Vec<SessionEventPayload>, SessionError> {
        let pending = run
            .take_pending(approval_id)
            .ok_or(SessionError::Conflict)?;
        let (delivered, confirmation) = oneshot::channel();
        pending
            .decide
            .send((decision.clone(), delivered))
            .map_err(|_| SessionError::Unavailable)?;
        if confirmation.await != Ok(true) {
            return Err(SessionError::Unavailable);
        }
        Ok(vec![
            SessionEventPayload::ApprovalResolved {
                approval_id,
                decision,
            },
            state(SessionState::Running, RunOutcome::None),
        ])
    }

    /// Answers the run's requests one at a time until its processes are gone.
    pub(crate) async fn serve(self: Arc<Self>, run: Arc<Run>, mut pipe: NamedPipeServer) {
        let _serving = Serving(&run);
        let mut seen = HashSet::new();
        loop {
            tokio::select! {
                connected = pipe.connect() => if connected.is_err() { return },
                () = run.ended() => return,
            }
            self.exchange(&run, &mut pipe, &mut seen).await;
            if !self.adapter.keep_serving() {
                return;
            }
            if pipe.disconnect().is_err() {
                return;
            }
        }
    }

    async fn exchange(&self, run: &Run, pipe: &mut NamedPipeServer, seen: &mut HashSet<String>) {
        let Ok(request) = receive(pipe, run.id).await else {
            run.bridge_lost.store(true, Ordering::Release);
            run.denied.store(true, Ordering::Release);
            return;
        };
        let id = &request.tool_use_id;
        let shown = if id.is_empty() || id.len() > 200 || !id.bytes().all(|b| b.is_ascii_graphic())
        {
            Err("Devpulse could not read this request.")
        } else if !seen.insert(id.clone()) {
            Err("This request was already made.")
        } else {
            self.adapter.present(&run.session, &request)
        };
        let shown = match shown {
            Ok(shown) => shown,
            Err(reason) => return deny(run, pipe, reason).await,
        };
        let approval = SessionApproval {
            id: Uuid::new_v4(),
            project_id: run.project_id,
            session_id: run.session_id,
            run_id: run.id,
            revision: 1,
            provider_request_id: request.tool_use_id,
            action: shown.action,
            resources: shown.resources,
            state: ApprovalState::Pending,
            detail: None,
        };
        let approval_id = approval.id;
        let (decide, mut decision) = oneshot::channel();
        let _waiting = run.pace.waiting();
        // Before the request is visible, because an answer can follow at once.
        *lock(&run.pending) = Some(Pending {
            approval_id,
            decide,
        });
        let asked = vec![SessionEventPayload::ApprovalAsked { approval }];
        if self.report(run, asked).await.is_err() {
            run.take_pending(approval_id);
            return deny(run, pipe, "Devpulse could not ask for approval.").await;
        }
        let withdrawn = tokio::select! {
            biased;
            decided = &mut decision => return finish(run, pipe, decided).await,
            () = sleep(self.config.approval_deadline) => WithdrawnReason::Expired,
            _ = pipe.read_u8() => {
                run.bridge_lost.store(true, Ordering::Release);
                WithdrawnReason::ConnectionLost
            }
            () = run.ended() => WithdrawnReason::ConnectionLost,
        };
        if run.take_pending(approval_id).is_none() {
            // A decision or a stop took the request first.
            return finish(run, pipe, decision.await).await;
        }
        deny(run, pipe, "Nobody approved this in time.").await;
        let withdrawn = SessionEventPayload::ApprovalWithdrawn {
            approval_id,
            reason: withdrawn,
        };
        let running = state(SessionState::Running, RunOutcome::None);
        let _ = self.report(run, vec![withdrawn, running]).await;
    }
}

async fn deny(run: &Run, pipe: &mut NamedPipeServer, reason: &str) {
    run.denied.store(true, Ordering::Release);
    if !answer(pipe, run.id, Answer::Deny(reason.into())).await {
        run.bridge_lost.store(true, Ordering::Release);
    }
}

async fn finish(
    run: &Run,
    pipe: &mut NamedPipeServer,
    decided: Result<(Decision, oneshot::Sender<bool>), oneshot::error::RecvError>,
) {
    let (reply, confirm) = match decided {
        Ok((Decision::Once, confirm)) => (Answer::Allow, confirm),
        Ok((Decision::Reject, confirm)) => {
            run.denied.store(true, Ordering::Release);
            (Answer::Deny("The user denied this.".into()), confirm)
        }
        Err(_) => return deny(run, pipe, "The run was stopped.").await,
    };
    // Until the helper confirms, it may have denied what the user allowed.
    run.uncertain.store(true, Ordering::Release);
    let confirmed = answer(pipe, run.id, reply).await;
    if confirmed {
        run.uncertain.store(false, Ordering::Release);
    } else {
        run.job.terminate();
    }
    let _ = confirm.send(confirmed);
}
