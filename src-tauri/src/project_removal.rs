//! What the user is asked before a project is removed, and told if that then fails.
use devpulse_core::CoreError;

/// `active` says whether the project has a session that may be running.
pub(crate) fn question(name: &str, folder: &str, active: bool) -> String {
    let stops = match active {
        true => " Its active sessions will be stopped.",
        false => "",
    };
    format!(
        "Remove {name} from Devpulse? This permanently deletes its saved history, notes, tasks, reminders and sessions from Devpulse. The folder and its files are not changed.{stops}\n\n{folder}"
    )
}

/// The error of a removal that failed after the project's sessions were turned off. Other errors
/// can also come from before that, so the window could not tell what has changed.
pub(crate) fn refused(error: CoreError) -> CoreError {
    match error {
        CoreError::ProjectSessionsActive | CoreError::ProjectNotFound => error,
        _ => CoreError::ProjectRemovalFailed,
    }
}
