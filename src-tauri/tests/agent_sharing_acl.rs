#![cfg(windows)]

#[test]
fn only_the_local_main_webview_has_agent_sharing_commands() {
    let manifest = include_str!("../build.rs");
    let capability: serde_json::Value =
        serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
    assert_eq!(capability["windows"], serde_json::json!(["main"]));
    assert_ne!(capability["local"], false);
    assert!(capability.get("remote").is_none());
    let permissions = capability["permissions"].as_array().unwrap();
    for (command, grant) in [
        (
            "get_project_agent_sharing",
            "allow-get-project-agent-sharing",
        ),
        (
            "set_project_agent_sharing",
            "allow-set-project-agent-sharing",
        ),
    ] {
        assert!(
            manifest.contains(&format!("\"{command}\"")),
            "missing application manifest command {command}"
        );
        assert!(
            permissions.iter().any(|permission| permission == grant),
            "missing main window grant {grant}"
        );
    }
}
