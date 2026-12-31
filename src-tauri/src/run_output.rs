//! Follows what one run prints: what of it is stored, what is only a draft, and whether
//! Devpulse can vouch for how the run ended.
use std::{collections::HashSet, ops::ControlFlow};

use devpulse_core::*;
use serde_json::Value;
use tokio::{process::ChildStdout, sync::mpsc};
use uuid::Uuid;

use crate::{
    run_pace::Overdue,
    run_stream::{DraftText, ReadEnd, draft, read_lines, shorten},
    run_supervisor::{Run, RunAdapter, Unsaved, label},
};

/// How much activity of one run is stored, in bytes of its stored form.
const ACTIVITY_LIMIT: usize = 4 * 1024 * 1024;
/// A longer draft is no longer sent, in bytes. The complete text follows once it is written.
const DRAFT_LIMIT: usize = 64 * 1024;
/// A longer message identity is not remembered.
const MESSAGE_ID_LIMIT: usize = 200;

/// What is known about a run. The supervisor owns every field and fills it in. While
/// [`RunAdapter::message`] reads a message, these are the facts from before that message.
#[derive(Default)]
pub struct RunFacts {
    /// The first `init` message.
    pub init: Option<Value>,
    /// The latest `result` message.
    pub result: Option<Value>,
    /// The `uuid` of each message with stored activity. A repeated one is skipped. Storing
    /// ends at the activity limit, which also bounds this.
    pub seen: HashSet<String>,
    /// Whether any output was not read, or was rejected by the adapter.
    pub unreadable: bool,
    /// Whether the user denied any request. Set when the run ends.
    pub denied: bool,
    /// Whether any request was denied without the user. Set when the run ends. An adapter may
    /// set it earlier, for a denial that the provider reports without saying whose it was; the
    /// supervisor then keeps it.
    pub refused: bool,
    /// Whether the connection to the approval helper failed during a request. Set when the
    /// run ends, and kept like `refused`. The run then never ends as a success.
    pub bridge_lost: bool,
    /// Whether a result came before the run said how it started. Set by an adapter that does
    /// not trust such a run.
    pub early_result: bool,
}

/// The text of one block so far, which replaces the draft before it. Never stored or logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunDraft {
    pub project_id: Uuid,
    pub session_id: Uuid,
    pub run_id: Uuid,
    /// The provider's ID. Every block of a message has the same one.
    pub message_id: String,
    pub text: String,
}

/// Why Devpulse cannot vouch for how a run ended.
#[derive(Debug)]
pub(crate) enum Doubt {
    Unreadable,
    /// The adapter's reason.
    Rejected(String),
    TooLong,
    Overdue(Overdue),
    Approval,
    HelperLost,
}

impl Doubt {
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Unreadable => {
                "Part of this run's output could not be read, so its outcome is unknown."
            }
            Self::Rejected(reason) if !reason.trim().is_empty() => reason,
            Self::Rejected(_) => {
                "Devpulse ended this run because of what it reported. Its outcome is unknown."
            }
            Self::TooLong => {
                "Devpulse ended this run because it printed a line that was too long. Its outcome is unknown."
            }
            Self::Overdue(Overdue::Start) => {
                "Devpulse ended this run because it did not start in time. Its outcome is unknown."
            }
            Self::Overdue(Overdue::Stall) => {
                "Devpulse ended this run because it printed nothing for too long. Its outcome is unknown."
            }
            Self::Approval => {
                "Devpulse could not confirm an approval with this run, so its outcome is unknown."
            }
            Self::HelperLost => {
                "The approval helper stopped during this run, so its outcome is unknown."
            }
        }
    }
}

/// Queues what a run reports, and limits its activity. Never waits for it to be saved, because
/// a process whose output is not read stops.
pub(crate) struct Activity {
    unsaved: Unsaved,
    /// How many more bytes are stored.
    left: usize,
    full: bool,
    /// The activity of the last result, if it came after the limit. Stored when the run ends.
    late_result: Vec<SessionEventPayload>,
    last_error: Option<String>,
}

impl Activity {
    /// Returns whether anything was queued.
    fn add(&mut self, shown: Vec<SessionEventPayload>, is_result: bool) -> bool {
        if is_result {
            self.late_result.clear();
        }
        let mut stored = vec![];
        for payload in shown {
            let size = activity_size(&payload);
            let fits = size == 0 || (!self.full && size <= self.left);
            if (fits || is_result)
                && let SessionEventPayload::ErrorReported { message } = &payload
            {
                self.last_error = Some(message.clone());
            }
            if fits {
                self.left -= size;
                stored.push(payload);
                continue;
            }
            if !self.full {
                self.full = true;
                stored.push(SessionEventPayload::ErrorReported {
                    message:
                        "This run printed more than Devpulse keeps. Later output is not shown."
                            .into(),
                });
            }
            if is_result {
                self.late_result.push(payload);
            }
        }
        let added = !stored.is_empty();
        if added {
            let _ = self.unsaved.send(stored);
        }
        added
    }

    /// Queues what the end of the run shows, after everything that it printed.
    pub(crate) fn close(&mut self, shown: Vec<SessionEventPayload>) {
        self.add(shown, false);
    }

    /// Queues the end of the run, with an error unless the run already reported the same one.
    /// The error always fits a stored event, because it is saved together with the end.
    pub(crate) fn end(self, error: Option<String>, ended: SessionEventPayload) {
        if !self.late_result.is_empty() {
            let _ = self.unsaved.send(self.late_result);
        }
        let error = error.map(|message| match message.trim() {
            "" => "This run ended with an error.".into(),
            _ => shorten(&message, ERROR_TEXT_LIMIT),
        });
        let error = error.filter(|message| self.last_error.as_ref() != Some(message));
        let error = error.map(|message| SessionEventPayload::ErrorReported { message });
        let _ = self
            .unsaved
            .send(error.into_iter().chain([ended]).collect());
    }
}

/// What activity counts towards the limit. Anything else is always stored and counts nothing.
fn activity_size(payload: &SessionEventPayload) -> usize {
    use SessionEventPayload::*;
    match payload {
        OutputAdded { .. }
        | ToolStarted { .. }
        | ToolFinished { .. }
        | UsageReported { .. }
        | RetryReported
        | ErrorReported { .. } => serde_json::to_vec(payload).map_or(usize::MAX, |json| json.len()),
        _ => 0,
    }
}

/// Sends text while it is written, without ever waiting for it to be taken.
struct Drafts {
    sender: Option<mpsc::Sender<RunDraft>>,
    message_id: String,
    text: String,
}

impl Drafts {
    fn add(&mut self, run: &Run, part: DraftText) {
        let Some(sender) = &self.sender else { return };
        match part {
            DraftText::MessageStarted(id) => {
                self.message_id = id;
                self.text.clear();
            }
            DraftText::BlockStarted => self.text.clear(),
            DraftText::Added(text) => {
                if self.message_id.is_empty() || self.text.len() > DRAFT_LIMIT {
                    return;
                }
                self.text.push_str(&text);
                if self.text.len() > DRAFT_LIMIT {
                    return;
                }
                let _ = sender.try_send(RunDraft {
                    project_id: run.project_id,
                    session_id: run.session_id,
                    run_id: run.id,
                    message_id: self.message_id.clone(),
                    text: self.text.clone(),
                });
            }
        }
    }
}

/// Follows what one run prints.
pub(crate) struct Follower<'a, A> {
    adapter: &'a A,
    run: &'a Run,
    pub(crate) facts: RunFacts,
    pub(crate) activity: Activity,
    drafts: Drafts,
    pub(crate) doubt: Option<Doubt>,
}

impl<'a, A: RunAdapter> Follower<'a, A> {
    pub(crate) fn new(
        adapter: &'a A,
        run: &'a Run,
        unsaved: Unsaved,
        drafts: Option<mpsc::Sender<RunDraft>>,
    ) -> Self {
        Self {
            adapter,
            run,
            facts: RunFacts::default(),
            activity: Activity {
                unsaved,
                left: ACTIVITY_LIMIT,
                full: false,
                late_result: vec![],
                last_error: None,
            },
            drafts: Drafts {
                sender: drafts,
                message_id: String::new(),
                text: String::new(),
            },
            doubt: None,
        }
    }

    /// Reads the output until it ends or the run must end.
    pub(crate) async fn follow(&mut self, output: ChildStdout) {
        let doubt = match read_lines(output, |line| self.line(line)).await {
            ReadEnd::Complete => return,
            // Set together with the reason.
            ReadEnd::Stopped => self.doubt.take().unwrap_or(Doubt::Rejected(String::new())),
            ReadEnd::TooLong => Doubt::TooLong,
            ReadEnd::Failed => Doubt::Unreadable,
        };
        self.facts.unreadable = true;
        self.doubt = Some(doubt);
        self.run.end();
    }

    fn line(&mut self, line: &[u8]) -> ControlFlow<()> {
        self.run.pace.output();
        if line.trim_ascii().is_empty() {
            return ControlFlow::Continue(());
        }
        let Ok(message) = serde_json::from_slice::<Value>(line) else {
            // What follows can still be shown.
            self.facts.unreadable = true;
            self.doubt = Some(Doubt::Unreadable);
            return ControlFlow::Continue(());
        };
        let shows = self.facts.init.is_some() && !self.activity.full;
        if let Some(part) = draft(&message).filter(|_| shows) {
            self.drafts.add(self.run, part);
        }
        let id = message["uuid"].as_str();
        let id = id.filter(|id| !id.is_empty() && id.len() <= MESSAGE_ID_LIMIT);
        let is_init = message["type"] == "system" && message["subtype"] == "init";
        // An `init` message is always checked: it can say something new under an old ID.
        if !is_init && id.is_some_and(|id| self.facts.seen.contains(id)) {
            return ControlFlow::Continue(());
        }
        let shown = match self
            .adapter
            .message(&self.run.session, &mut self.facts, &message)
        {
            Ok(shown) => shown,
            Err(error) => {
                let provider = label(self.adapter.kind());
                tracing::warn!(%error, "{provider} session ended by Devpulse");
                self.doubt = Some(Doubt::Rejected(error));
                return ControlFlow::Break(());
            }
        };
        let is_result = message["type"] == "result";
        if self.activity.add(shown, is_result)
            && let Some(id) = id
        {
            self.facts.seen.insert(id.into());
        }
        if is_result {
            self.facts.result = Some(message);
        } else if is_init {
            self.run.pace.started();
            self.facts.init.get_or_insert(message);
        }
        ControlFlow::Continue(())
    }
}

/// How a run ended for the user. A doubt overrides what the adapter made of it, except for a
/// failure that the provider reported after its helper was lost: that does not claim that
/// anything was completed.
pub(crate) fn settle(
    ended: (SessionState, RunOutcome, Option<String>),
    doubt: Option<Doubt>,
    provider_failed: bool,
) -> (SessionState, RunOutcome, Option<String>) {
    let text = match (doubt, ended) {
        (None, ended) => return ended,
        (Some(Doubt::HelperLost), ended) if provider_failed && ended.1 == RunOutcome::Failed => {
            return ended;
        }
        // The adapter can know better what was wrong with the output, unless it took the run
        // for finished.
        (Some(Doubt::Unreadable), (SessionState::Interrupted, RunOutcome::Unknown, Some(text))) => {
            text
        }
        (Some(doubt), _) => doubt.text().into(),
    };
    (SessionState::Interrupted, RunOutcome::Unknown, Some(text))
}
