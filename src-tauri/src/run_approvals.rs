//! Asks the user about each request of a run, one at a time, and passes the decisions on. Every
//! doubt is a denial.
use std::{
    collections::HashSet,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use chrono::{DateTime, Utc};
use devpulse_core::*;
use tokio::{
    io::AsyncReadExt,
    net::windows::named_pipe::NamedPipeServer,
    sync::oneshot,
    task::spawn_blocking,
    time::{Instant, sleep_until, timeout},
};
use uuid::Uuid;

use crate::{
    approval_ipc::{Answer, ApprovalRequest, answer, receive},
    approval_request::Shown,
    run_supervisor::{Run, RunAdapter, Supervisor, lock, state},
};

/// How long checking the consent for an approved request again may take, and then the file. With
/// the 3 seconds that the helper has to confirm the answer, this is less than
/// [`PROVIDER_TIMEOUT`].
const CONSENT_CHECK_LIMIT: Duration = Duration::from_millis(800);
const FILE_CHECK_LIMIT: Duration = Duration::from_millis(1000);
/// How long checking an approved request again may take in all. A run whose processes are gone
/// must be given longer than this to finish serving, see `SupervisorConfig::exit_limit`.
pub(crate) const RECHECK_LIMIT: Duration = FILE_CHECK_LIMIT.saturating_add(CONSENT_CHECK_LIMIT);
/// How long a request waits for the run's `init` message. The provider prints that before it
/// asks, but Devpulse reads the output and the requests separately.
const INIT_LIMIT: Duration = Duration::from_secs(2);

const STOPPED: &str = "The run was stopped.";
const EXPIRED: &str = "Nobody approved this in time.";
const UNCHECKED: &str = "Devpulse could not check whether this is still allowed. Ask again.";
const CHANGED: &str = "The file changed after this was shown to the user. Read it again.";

type Verdict = (Answer, oneshot::Sender<Delivery>);

/// What became of an answer.
#[derive(Debug, PartialEq, Eq)]
enum Delivery {
    Confirmed,
    Unconfirmed,
    /// The run was being ended, so an approval was not sent.
    Withheld,
}

/// The one request that waits for the user. Whoever takes it decides how it ends.
pub(crate) struct Pending {
    approval_id: Uuid,
    shown: Arc<Shown>,
    deadline: Instant,
    /// The answer, and where to say what became of it.
    decide: oneshot::Sender<Verdict>,
}

impl Pending {
    /// Also by the time that the user was shown, which the clock of the computer can pass first.
    fn is_expired(&self) -> bool {
        let shown = self.shown.detail.as_ref().map(|detail| &detail.expires_at);
        let passed = |at: &String| {
            DateTime::parse_from_rfc3339(at).map_or(true, |expires_at| Utc::now() >= expires_at)
        };
        Instant::now() >= self.deadline || shown.is_some_and(passed)
    }
}

/// Why an approval of the user is not passed on.
enum Refused {
    /// The run is being ended, so nothing can be answered.
    Ending,
    NotAllowed,
    /// Whether the user still allows the run could not be checked. The run goes on.
    Unchecked,
    Expired,
    Changed,
}

/// Ends the run if approvals stop being served while its processes still live.
struct Serving<'a>(&'a Run);

impl Drop for Serving<'_> {
    fn drop(&mut self) {
        if !*self.0.over.borrow() {
            self.0.uncertain.store(true, Ordering::Release);
            self.0.end();
        }
    }
}

impl Run {
    fn take_pending(&self, approval_id: Uuid) -> Option<Pending> {
        lock(&self.pending).take_if(|pending| pending.approval_id == approval_id)
    }
}

impl<A: RunAdapter> Supervisor<A> {
    /// Succeeds only once it is certain what became of the decision. An approval that cannot be
    /// passed on is a denial, and the request is then reported as withdrawn, not as approved.
    ///
    /// Dropping this before the answer is sent denies the request.
    pub(crate) async fn deliver(
        self: &Arc<Self>,
        run: &Arc<Run>,
        approval_id: Uuid,
        decision: Decision,
    ) -> Result<Vec<SessionEventPayload>, SessionError> {
        let pending = run
            .take_pending(approval_id)
            .ok_or(SessionError::Conflict)?;
        let answer = match decision {
            Decision::Reject => {
                run.denied.store(true, Ordering::Release);
                Answer::Deny("The user denied this.".into())
            }
            // Nothing waits between these checks and sending the answer.
            Decision::Once => match self.recheck(run, &pending).await {
                Ok(()) => Answer::Allow,
                Err(refused) => return Ok(withdraw(run, pending, refused).await),
            },
        };
        let (delivered, confirmation) = oneshot::channel();
        pending
            .decide
            .send((answer, delivered))
            .map_err(|_| SessionError::Unavailable)?;
        match confirmation.await {
            Ok(Delivery::Confirmed) => {}
            Ok(Delivery::Withheld) => {
                return Ok(withdrawn(approval_id, WithdrawnReason::ConnectionLost));
            }
            Ok(Delivery::Unconfirmed) | Err(_) => return Err(SessionError::Unavailable),
        }
        Ok(vec![
            SessionEventPayload::ApprovalResolved {
                approval_id,
                decision,
            },
            state(SessionState::Running, RunOutcome::None),
        ])
    }

    /// Whether an approval may still be passed on. Every doubt refuses it.
    async fn recheck(self: &Arc<Self>, run: &Arc<Run>, pending: &Pending) -> Result<(), Refused> {
        let allowed = timeout(
            CONSENT_CHECK_LIMIT,
            self.adapter.still_allowed(&run.session),
        );
        match allowed.await {
            Ok(Ok(true)) => {}
            _ if run.is_ending() => return Err(Refused::Ending),
            Ok(Ok(false)) => return Err(Refused::NotAllowed),
            Ok(Err(refusal)) => {
                let reason = refusal.reason;
                tracing::warn!(%reason, "An approval was not passed on, because checking the consent failed");
                return Err(Refused::Unchecked);
            }
            Err(_) => {
                tracing::warn!(
                    "An approval was not passed on, because checking the consent took too long"
                );
                return Err(Refused::Unchecked);
            }
        }
        // After the consent, because a program can change the file at any time. Claude Code reads
        // it again when it applies the change, so a moment always remains.
        let (this, checked, shown) = (self.clone(), run.clone(), pending.shown.clone());
        let valid = spawn_blocking(move || this.adapter.still_valid(&checked.session, &shown));
        let valid = matches!(timeout(FILE_CHECK_LIMIT, valid).await, Ok(Ok(true)));
        // Last, because the checks above take time. Neither of these waits.
        if run.is_ending() {
            Err(Refused::Ending)
        } else if pending.is_expired() {
            Err(Refused::Expired)
        } else if !valid {
            Err(Refused::Changed)
        } else {
            Ok(())
        }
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

    async fn exchange(
        self: &Arc<Self>,
        run: &Arc<Run>,
        pipe: &mut NamedPipeServer,
        seen: &mut HashSet<String>,
    ) {
        let Ok(request) = receive(pipe, run.id).await else {
            run.refused.store(true, Ordering::Release);
            return self.lose_bridge(run);
        };
        let id = request.tool_use_id.clone();
        // Before the request is read, so that it never waits longer than the user was told.
        let deadline = Instant::now() + self.config.approval_deadline;
        let shown = if id.is_empty() || id.len() > 200 || !id.bytes().all(|b| b.is_ascii_graphic())
        {
            Err("Devpulse could not read this request.")
        } else if !seen.insert(id.clone()) {
            Err("This request was already made.")
        } else if !has_started(run).await {
            Err("Devpulse could not check how this run started.")
        } else {
            self.present(run, request).await
        };
        let shown = match shown {
            Ok(shown) => Arc::new(shown),
            Err(reason) => return self.refuse(run, pipe, reason).await,
        };
        let approval = SessionApproval {
            id: Uuid::new_v4(),
            project_id: run.project_id,
            session_id: run.session_id,
            run_id: run.id,
            revision: 1,
            provider_request_id: id,
            action: shown.action.clone(),
            resources: shown.resources.clone(),
            state: ApprovalState::Pending,
            detail: shown.detail.clone(),
        };
        let approval_id = approval.id;
        let (decide, mut decision) = oneshot::channel();
        let _waiting = run.pace.waiting();
        // Before the request is visible, because an answer can follow at once.
        *lock(&run.pending) = Some(Pending {
            approval_id,
            shown,
            deadline,
            decide,
        });
        let asked = vec![SessionEventPayload::ApprovalAsked { approval }];
        if self.report(run, asked).await.is_err() {
            run.take_pending(approval_id);
            let reason = "Devpulse could not ask for approval.";
            return self.refuse(run, pipe, reason).await;
        }
        let reason = tokio::select! {
            biased;
            decided = &mut decision => return self.respond(run, pipe, decided).await,
            () = sleep_until(deadline) => WithdrawnReason::Expired,
            _ = pipe.read_u8() => {
                self.lose_bridge(run);
                WithdrawnReason::ConnectionLost
            }
            () = run.ended() => WithdrawnReason::ConnectionLost,
        };
        if run.take_pending(approval_id).is_none() {
            // A decision or a stop took the request first.
            return self.respond(run, pipe, decision.await).await;
        }
        self.deny(run, pipe, EXPIRED).await;
        let _ = self.report(run, withdrawn(approval_id, reason)).await;
    }

    async fn present(
        self: &Arc<Self>,
        run: &Arc<Run>,
        request: ApprovalRequest,
    ) -> Result<Shown, &'static str> {
        let (this, run) = (self.clone(), run.clone());
        let shown = spawn_blocking(move || {
            let deadline = this.config.approval_deadline;
            this.adapter.present(&run.session, &request, deadline)
        });
        let failed = Err("Devpulse could not check this request.");
        shown.await.unwrap_or(failed)
    }

    fn lose_bridge(&self, run: &Run) {
        run.bridge_lost.store(true, Ordering::Release);
        if self.adapter.ends_without_helper() {
            run.end();
        }
    }

    /// Denies a request that the user never saw, and tells the user why.
    async fn refuse(&self, run: &Run, pipe: &mut NamedPipeServer, reason: &'static str) {
        self.deny(run, pipe, reason).await;
        let reason = reason.into();
        let refused = vec![SessionEventPayload::RequestRefused { reason }];
        let _ = self.report(run, refused).await;
    }

    async fn deny(&self, run: &Run, pipe: &mut NamedPipeServer, reason: &str) {
        run.refused.store(true, Ordering::Release);
        if !answer(pipe, run.id, Answer::Deny(reason.into())).await {
            self.lose_bridge(run);
        }
    }

    async fn respond(
        &self,
        run: &Run,
        pipe: &mut NamedPipeServer,
        decided: Result<Verdict, oneshot::error::RecvError>,
    ) {
        let Ok((reply, confirm)) = decided else {
            return self.deny(run, pipe, STOPPED).await;
        };
        let doubt = if reply == Answer::Allow {
            // The run can have been stopped since the last check.
            if run.is_ending() {
                let _ = confirm.send(Delivery::Withheld);
                return self.deny(run, pipe, STOPPED).await;
            }
            // Until the helper confirms, it may have denied what the user allowed.
            &run.uncertain
        } else {
            // Nothing is allowed, whatever the helper read. It is only lost.
            &run.bridge_lost
        };
        let before = doubt.swap(true, Ordering::AcqRel);
        let delivery = if answer(pipe, run.id, reply).await {
            doubt.store(before, Ordering::Release);
            Delivery::Confirmed
        } else {
            run.end();
            Delivery::Unconfirmed
        };
        let _ = confirm.send(delivery);
    }
}

/// Whether the provider has reported a valid start, or does so now.
async fn has_started(run: &Run) -> bool {
    tokio::select! {
        biased;
        started = timeout(INIT_LIMIT, run.pace.has_started()) => started.is_ok(),
        () = run.ended() => false,
    }
}

/// Denies a request that the user approved. Nothing was allowed, whether or not the helper
/// confirms that, so what happened to the request is certain.
async fn withdraw(run: &Run, pending: Pending, refused: Refused) -> Vec<SessionEventPayload> {
    let approval_id = pending.approval_id;
    let (reason, text) = match refused {
        Refused::Ending => {
            drop(pending);
            return withdrawn(approval_id, WithdrawnReason::ConnectionLost);
        }
        Refused::NotAllowed => (WithdrawnReason::ConnectionLost, STOPPED),
        Refused::Unchecked => (WithdrawnReason::CheckFailed, UNCHECKED),
        Refused::Expired => (WithdrawnReason::Expired, EXPIRED),
        Refused::Changed => (WithdrawnReason::TargetChanged, CHANGED),
    };
    run.refused.store(true, Ordering::Release);
    let (delivered, confirmation) = oneshot::channel();
    if pending
        .decide
        .send((Answer::Deny(text.into()), delivered))
        .is_ok()
    {
        let _ = confirmation.await;
    }
    if matches!(refused, Refused::NotAllowed) {
        run.end();
    }
    withdrawn(approval_id, reason)
}

fn withdrawn(approval_id: Uuid, reason: WithdrawnReason) -> Vec<SessionEventPayload> {
    vec![
        SessionEventPayload::ApprovalWithdrawn {
            approval_id,
            reason,
        },
        state(SessionState::Running, RunOutcome::None),
    ]
}
