//! Decides whether a run makes progress in time. Knows nothing about processes.
use std::time::Duration;

use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

/// The time limit that a run passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overdue {
    Start,
    Stall,
}

/// Whether a run makes progress in time.
pub struct Pace {
    began: Instant,
    now: watch::Sender<Progress>,
}

#[derive(Clone, Copy)]
struct Progress {
    started: bool,
    /// An approval waits for the user.
    waiting: bool,
    /// When the current silence began.
    since: Instant,
}

/// Pauses the silence until it is dropped.
pub struct ApprovalWait<'a>(&'a Pace);

impl Drop for ApprovalWait<'_> {
    fn drop(&mut self) {
        self.0.now.send_modify(|now| {
            now.waiting = false;
            now.since = Instant::now();
        });
    }
}

impl Pace {
    #[allow(clippy::new_without_default)] // It starts a clock.
    pub fn new() -> Self {
        let began = Instant::now();
        let now = Progress {
            started: false,
            waiting: false,
            since: began,
        };
        Self {
            began,
            now: watch::Sender::new(now),
        }
    }

    pub fn started(&self) {
        self.now.send_modify(|now| now.started = true);
    }

    /// Returns once the run has started.
    pub async fn has_started(&self) {
        // The sender lives in `self`, so this cannot fail.
        let _ = self.now.subscribe().wait_for(|now| now.started).await;
    }

    pub fn output(&self) {
        self.now.send_modify(|now| now.since = Instant::now());
    }

    pub fn waiting(&self) -> ApprovalWait<'_> {
        self.now.send_modify(|now| now.waiting = true);
        ApprovalWait(self)
    }

    /// Returns once a limit is passed.
    pub async fn overdue(&self, start_limit: Duration, stall_limit: Duration) -> Overdue {
        let mut changes = self.now.subscribe();
        loop {
            let now = *changes.borrow_and_update();
            let (limit, deadline) = if !now.started {
                (Overdue::Start, Some(self.began + start_limit))
            } else if now.waiting {
                (Overdue::Stall, None)
            } else {
                (Overdue::Stall, Some(now.since + stall_limit))
            };
            let passed = async {
                match deadline {
                    Some(deadline) => sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                // The sender lives in `self`, so this cannot fail.
                _ = changes.changed() => {}
                () = passed => return limit,
            }
        }
    }
}
