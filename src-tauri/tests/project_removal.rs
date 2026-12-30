#[path = "../src/project_removal.rs"]
mod project_removal;

use project_removal::question;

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
