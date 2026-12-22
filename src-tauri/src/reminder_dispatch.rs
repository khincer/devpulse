use devpulse_core::{PlanningError, PlanningRepository};

/// Reconcile durable deadlines before publishing a window invalidation.
/// A failed pass is safe to retry: occurrence identity is enforced by storage.
pub(crate) async fn reconcile(
    repository: &impl PlanningRepository,
    now: String,
    publish: impl FnOnce(),
) -> Result<(), PlanningError> {
    if repository.process_due_reminders(now).await? > 0 {
        publish();
    }
    Ok(())
}
