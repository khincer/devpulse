#[test]
fn session_api_is_local_and_does_not_export_internal_dispatch() {
    let build = include_str!("../build.rs");
    let api = include_str!("../src/lib.rs");
    let capability = include_str!("../capabilities/main.json");
    for name in [
        "get_claude_readiness",
        "get_session_grant",
        "set_session_enabled",
        "list_coding_sessions",
        "link_task_session",
        "start_coding_session",
        "resume_coding_session",
        "stop_coding_session",
        "delete_coding_session",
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
        "start_simulated_session",
        "resume_simulated_session",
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
    for unchecked in ["set_grant(", "SessionService", "LIVE_CLAUDE", "claude_open"] {
        assert!(
            !commands.contains(unchecked),
            "only the hub gives consent and checks the gate: {unchecked}"
        );
    }
}

/// The name and type of every argument, for each command of a module.
fn commands(module: &str) -> Vec<(String, Vec<(String, String)>)> {
    let source = module.replace("\r\n", "\n");
    let bodies = source.split("#[tauri::command]").skip(1);
    bodies
        .map(|body| {
            let (_, function) = body.split_once(" fn ").unwrap();
            let (name, rest) = function.split_once('(').unwrap();
            let (arguments, _) = rest.split_once(") ->").unwrap();
            let arguments = arguments.replace("State<'_, AppState>", "State");
            let arguments = arguments.split(',').map(str::trim);
            let arguments = arguments.filter(|argument| !argument.is_empty());
            let split = |argument: &str| {
                let (name, kind) = argument.split_once(": ").unwrap();
                (name.to_owned(), kind.to_owned())
            };
            (name.to_owned(), arguments.map(split).collect())
        })
        .collect()
}

#[test]
fn no_session_command_accepts_a_path_a_program_arguments_or_environment() {
    let commands = commands(include_str!("../src/coding_sessions.rs"));
    let registered = include_str!("../src/lib.rs").matches("            coding_sessions::");
    // The two events are registered the same way.
    assert_eq!(commands.len() + 2, registered.count());
    for (command, arguments) in commands {
        for (name, kind) in arguments {
            let allowed = match kind.as_str() {
                // Text that is only ever a prompt.
                "String" => name == "prompt",
                "AppHandle"
                | "State"
                | "Uuid"
                | "Option<Uuid>"
                | "bool"
                | "i32"
                | "u32"
                | "SessionCursor"
                | "Decision"
                | "SessionProviderKind" => true,
                _ => false,
            };
            assert!(allowed, "{command} accepts {name}: {kind}");
        }
    }
}
