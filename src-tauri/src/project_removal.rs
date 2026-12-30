//! What the user is asked before a project is removed.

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
