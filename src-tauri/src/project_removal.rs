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

/// The error of a removal that failed after Devpulse tried to turn the project's sessions off.
/// The window says that they are off, so it must know whether that is certain: `withdrawn`.
pub(crate) fn refused(error: CoreError, withdrawn: bool) -> CoreError {
    match error {
        CoreError::ProjectNotFound => error,
        _ if !withdrawn => CoreError::ProjectRemovalUnconfirmed,
        CoreError::ProjectSessionsActive => error,
        _ => CoreError::ProjectRemovalFailed,
    }
}
