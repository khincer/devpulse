//! Limits how many runs live at once, whichever provider they belong to: one for each project and
//! three in the app.
use std::{
    collections::HashSet,
    sync::{Arc, Mutex, MutexGuard},
};

use uuid::Uuid;

const RUN_LIMIT: usize = 3;
const PROJECT_BUSY: &str =
    "A session is already running in this project. Wait until it is done, or stop it first.";
const APP_BUSY: &str =
    "Sessions are already running in three projects. Wait until one is done, or stop it first.";

/// The projects with a live run. Every provider of the app must have a clone of the same one.
#[derive(Clone, Default)]
pub struct RunSlots(Arc<Mutex<HashSet<Uuid>>>);

/// Counts a run from the start of its preparation until this is dropped.
pub struct RunSlot {
    slots: RunSlots,
    project_id: Uuid,
}

impl RunSlots {
    /// Checks both limits and counts the run in one step. The error is shown to the user.
    pub fn take(&self, project_id: Uuid) -> Result<RunSlot, &'static str> {
        let mut projects = self.projects();
        if projects.contains(&project_id) {
            return Err(PROJECT_BUSY);
        }
        if projects.len() >= RUN_LIMIT {
            return Err(APP_BUSY);
        }
        projects.insert(project_id);
        Ok(RunSlot {
            slots: self.clone(),
            project_id,
        })
    }

    fn projects(&self) -> MutexGuard<'_, HashSet<Uuid>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl Drop for RunSlot {
    fn drop(&mut self) {
        self.slots.projects().remove(&self.project_id);
    }
}
