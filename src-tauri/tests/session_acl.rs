#[test]
fn session_api_is_local_and_does_not_export_internal_dispatch() {
    let build = include_str!("../build.rs");
    let api = include_str!("../src/lib.rs");
    let capability = include_str!("../capabilities/main.json");
    for name in [
        "get_session_grant",
        "set_session_enabled",
        "list_coding_sessions",
        "link_task_session",
        "start_simulated_session",
        "resume_simulated_session",
        "stop_coding_session",
        "get_session_snapshot",
        "get_session_events",
        "get_session_prompts",
        "list_session_titles",
        "list_session_approvals",
        "reply_session_approval",
    ] {
        assert!(
            build.contains(&format!("\"{name}\"")),
            "missing manifest {name}"
        );
        assert!(
            api.contains(&format!("coding_sessions::{name}")),
            "missing runtime command {name}"
        );
        assert!(
            capability.contains(&format!("allow-{}", name.replace('_', "-"))),
            "missing capability {name}"
        );
    }
    for internal in [
        "prepare",
        "apply",
        "mark_dispatching",
        "reconcile_session",
        "ingest",
    ] {
        assert!(!build.contains(&format!("\"{internal}\"")), "{internal}");
    }
    assert!(!include_str!("../src/agent_mcp.rs").contains("coding_sessions"));
    for private in ["prompts(", "titles("] {
        assert!(
            !include_str!("../src/agent_mcp.rs").contains(private),
            "agents must not read what the user typed: {private}"
        );
    }
    let commands = include_str!("../src/coding_sessions.rs");
    assert!(
        !commands.contains("SessionProviderKind::Claude"),
        "the desktop can only consent to the simulation"
    );
}
