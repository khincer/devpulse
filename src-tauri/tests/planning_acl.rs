#[test]
fn planning_commands_are_local_window_only() {
    let manifest = include_str!("../build.rs");
    let capability = include_str!("../capabilities/main.json");
    let api = include_str!("../src/lib.rs");
    for name in [
        "get_project_plan",
        "save_project_task",
        "delete_project_task",
        "save_project_milestone",
        "delete_project_milestone",
        "list_reminder_inbox",
        "dismiss_reminder",
        "snooze_reminder",
    ] {
        assert!(
            manifest.contains(&format!("\"{name}\"")),
            "missing manifest {name}"
        );
        assert!(
            capability.contains(&format!("allow-{}", name.replace('_', "-"))),
            "missing capability {name}"
        );
        assert!(
            api.contains(&format!("project_planning::{name}")),
            "missing runtime command {name}"
        );
    }
    assert!(!manifest.contains("\"process_due_reminders\""));
    assert!(!include_str!("../src/agent_mcp.rs").contains("project_planning"));
}
