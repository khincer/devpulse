//! Counts the live runs of a provider. Those of Claude are limited to one for each project and
//! three in the app.
use std::sync::{Arc, Mutex, MutexGuard};

use uuid::Uuid;

const RUN_LIMIT: usize = 3;
const PROJECT_BUSY: &str =
    "Claude is already working in this project. Wait until it is done, or stop it first.";
const APP_BUSY: &str =
    "Claude is already working in three projects. Wait until one is done, or stop it first.";

/// The project of every live run. Clones count together.
#[derive(Clone)]
pub struct RunSlots {
    limited: bool,
    live: Arc<Mutex<Vec<Uuid>>>,
}

/// Counts a run from the start of its preparation until this is dropped.
pub struct RunSlot {
    slots: RunSlots,
    project_id: Uuid,
}

impl RunSlots {
    pub fn limited() -> Self {
        Self::new(true)
    }

    pub fn unlimited() -> Self {
        Self::new(false)
    }

    fn new(limited: bool) -> Self {
        Self {
            limited,
            live: Arc::default(),
        }
    }

    /// Whether any run is live.
    pub fn in_use(&self) -> bool {
        !self.projects().is_empty()
    }

    /// Checks both limits and counts the run in one step. The error is shown to the user.
    pub fn take(&self, project_id: Uuid) -> Result<RunSlot, &'static str> {
        let mut projects = self.projects();
        if self.limited && projects.contains(&project_id) {
            return Err(PROJECT_BUSY);
        }
        if self.limited && projects.len() >= RUN_LIMIT {
            return Err(APP_BUSY);
        }
        projects.push(project_id);
        Ok(RunSlot {
            slots: self.clone(),
            project_id,
        })
    }

    fn projects(&self) -> MutexGuard<'_, Vec<Uuid>> {
        self.live.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl Drop for RunSlot {
    fn drop(&mut self) {
        let mut projects = self.slots.projects();
        if let Some(own) = projects.iter().position(|id| *id == self.project_id) {
            projects.swap_remove(own);
        }
    }
}
