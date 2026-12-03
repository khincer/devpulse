use devpulse_core::ProviderError;

use super::{
    apply_status, parse_deployments, parse_github_origin, parse_workflow_runs, read_origin,
};

#[test]
fn accepts_https_and_git_ssh_origin_forms() {
    for origin in [
        "https://GitHub.com/Example/dev.pulse.git",
        "git@github.com:Example/dev.pulse.git",
        "ssh://git@github.com/Example/dev.pulse",
    ] {
        assert_eq!(
            parse_github_origin(origin).as_deref(),
            Some("Example/dev.pulse")
        );
    }
}

#[test]
fn rejects_non_github_origins_and_extra_url_components() {
    for origin in [
        "https://github.com.example/owner/repo",
        "https://user:password@github.com/owner/repo",
        "https://github.com/owner/repo?branch=main",
        "https://github.com/owner/repo#ref",
        "https://github.com/owner/repo/extra",
        "https://github.com/o/repo%2Fother",
        "git@github.com:owner/..",
        "https://github.com/owner/repo\n",
    ] {
        assert_eq!(parse_github_origin(origin), None, "{origin:?}");
    }
}

#[test]
fn maps_actions_conclusion_and_builds_an_origin_scoped_url() {
    let result = parse_workflow_runs(
        br#"[{
            "databaseId":98765,"workflowName":"Production release",
            "status":"completed","conclusion":"failure",
            "createdAt":"2025-02-28T14:45:00Z","headSha":"a1b2c3",
            "url":"https://github.com.example/elsewhere"
        }]"#,
        "owner/repo",
    )
    .unwrap();
    assert_eq!(result[0].external_id, "run:98765");
    assert_eq!(result[0].title, "Production release");
    assert_eq!(result[0].state, "failure");
    assert_eq!(result[0].revision.as_deref(), Some("a1b2c3"));
    assert_eq!(
        result[0].url.as_deref(),
        Some("https://github.com/owner/repo/actions/runs/98765")
    );
}

#[test]
fn deployment_status_stays_unknown_until_github_reports_it() {
    let mut records = parse_deployments(
        br#"[{
            "id":9,"environment":"production","sha":"abc123",
            "created_at":"2025-02-28T15:00:00Z",
            "description":"Do not persist arbitrary deployment descriptions",
            "payload":{"secret":"never store this"}
        }]"#,
    )
    .unwrap();
    let record = &mut records[0];
    assert_eq!(record.external_id, "deployment:9");
    assert_eq!(record.title, "Deployment");
    assert_eq!(record.environment.as_deref(), Some("production"));
    assert_eq!(record.state, "unknown");
    apply_status(record, br#"[{"state":"made_up"}]"#);
    assert_eq!(record.state, "unknown");
    apply_status(record, br#"[{"state":"success"}]"#);
    assert_eq!(record.state, "success");
}

#[test]
fn malformed_provider_json_is_not_a_successful_empty_feed() {
    assert!(parse_workflow_runs(b"not JSON", "owner/repo").is_err());
    assert!(parse_deployments(br#"{"message":"not found"}"#).is_err());
    assert!(parse_deployments(br#"[{"id":0}]"#).is_err());
}

#[tokio::test]
async fn origin_is_read_from_the_exact_worktree_not_a_parent_repository() {
    use super::{resolve_tool, run};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let nested = root.join("nested");
    std::fs::create_dir(&nested).unwrap();

    let mut git = resolve_tool("git").unwrap();
    git.args(["init", "-q"]);
    run(git, root).await.unwrap();
    let mut git = resolve_tool("git").unwrap();
    git.args([
        "config",
        "--local",
        "remote.origin.url",
        "git@github.com:example/local-fixture.git",
    ]);
    run(git, root).await.unwrap();

    assert_eq!(read_origin(root).await.unwrap(), "example/local-fixture");
    assert!(matches!(
        read_origin(&nested).await,
        Err(ProviderError::NotConfigured)
    ));
}
