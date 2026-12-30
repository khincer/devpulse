#[path = "../src/project_removal.rs"]
mod project_removal;

use devpulse_core::CoreError;
use project_removal::{question, refused};

const STOPS: &str = "Its active sessions will be stopped.";

#[test]
fn the_question_says_that_active_sessions_are_stopped_only_if_there_are_any() {
    let quiet = question("Shop", "D:/shop", false);
    let active = question("Shop", "D:/shop", true);
    for text in [&quiet, &active] {
        assert!(text.starts_with("Remove Shop from Devpulse? This permanently deletes"));
        assert!(text.ends_with("\n\nD:/shop"));
    }
    assert!(!quiet.contains("stopped"));
    assert_eq!(active.replace(&format!(" {STOPS}"), ""), quiet);
    assert!(active.contains(STOPS));
}

#[test]
fn a_refusal_says_that_sessions_are_off_only_if_that_is_certain() {
    use CoreError::*;
    assert_eq!(refused(ProjectSessionsActive, true), ProjectSessionsActive);
    assert_eq!(refused(Storage, true), ProjectRemovalFailed);
    for error in [ProjectSessionsActive, Storage] {
        assert_eq!(refused(error, false), ProjectRemovalUnconfirmed);
    }
    for withdrawn in [true, false] {
        assert_eq!(refused(ProjectNotFound, withdrawn), ProjectNotFound);
    }
}
