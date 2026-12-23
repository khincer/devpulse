use super::*;

#[tokio::test]
async fn hidden_window_does_not_spend_an_authenticated_request() {
    let mut api = GitHub {
        slug: "acme/app".into(),
        cwd: PathBuf::new(),
        calls_left: MAX_GETS,
        can_read: &|| false,
    };
    assert!(matches!(
        api.active_runs("queued").await,
        Err(ProviderError::RequestFailed)
    ));
    assert_eq!(api.calls_left, MAX_GETS);
}

fn moved_run(status: &'static str) -> GitHubRun {
    serde_json::from_value(serde_json::json!({
        "id": 12, "workflow_id": 100, "event": "pull_request", "status": status,
        "run_attempt": 1, "created_at": "2026-12-01T00:00:00Z"
    }))
    .unwrap()
}

fn activity_manifest() -> ActivityManifest {
    ActivityManifest::parse(
        br#"{"version":1,"rules":[{"workflow_id":"100","event":"pull_request","role":"pr_ci"}]}"#,
    )
    .unwrap()
}

struct ScriptedFeed<F>(F);

#[async_trait::async_trait]
impl<F> ActiveRunFeed for ScriptedFeed<F>
where
    F: FnMut(&'static str) -> Result<Vec<GitHubRun>> + Send,
{
    async fn active_runs(&mut self, status: &'static str) -> Result<Vec<GitHubRun>> {
        (self.0)(status)
    }
}

#[tokio::test]
async fn idle_candidate_rechecks_statuses_and_detects_a_transition() {
    let mut seen = Vec::new();
    let runs = observe_active_runs(
        &activity_manifest(),
        &mut ScriptedFeed(|status| {
            seen.push(status);
            Ok(if seen.len() == 10 && status == "in_progress" {
                vec![moved_run(status)]
            } else {
                vec![]
            })
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        seen,
        [
            "queued",
            "requested",
            "pending",
            "waiting",
            "in_progress",
            "queued",
            "requested",
            "pending",
            "waiting",
            "in_progress"
        ]
    );
    assert_eq!(runs[0].status, "in_progress");
}

#[tokio::test]
async fn cross_status_transition_keeps_the_newer_observation_for_one_run() {
    let runs = observe_active_runs(
        &activity_manifest(),
        &mut ScriptedFeed(|status| {
            Ok(if matches!(status, "queued" | "in_progress") {
                vec![moved_run(status)]
            } else {
                vec![]
            })
        }),
    )
    .await
    .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "in_progress");
}

#[test]
fn requires_an_attempt_from_the_listing_or_the_attempt_specific_endpoint() {
    let fixture = r#"{
      "id": 12, "workflow_id": 100, "event": "push", "status": "in_progress",
      "created_at": "2026-12-01T00:00:00Z"
    }"#;
    let item: GitHubRun = serde_json::from_str(fixture).unwrap();
    assert!(matches!(
        item.to_evidence(None),
        Err(ProviderError::InvalidResponse)
    ));
    assert_eq!(item.to_evidence(Some(2)).unwrap().run.attempt, 2);
    let earlier = GitHubRun {
        run_attempt: Some(1),
        ..item
    };
    assert!(matches!(
        earlier.to_evidence(Some(2)),
        Err(ProviderError::InvalidResponse)
    ));
}

#[test]
fn rejects_incomplete_or_changed_page_coverage() {
    let first = PageState::default();
    assert_eq!(first.next(100, 101).unwrap(), Some(2));
    assert_eq!(first.next(1, 2), Err(ProviderError::InvalidResponse));
    assert_eq!(first.next(0, 0).unwrap(), None);
    let mut state = first;
    state.advance(100, 101);
    assert_eq!(state.next(1, 101).unwrap(), None);
    assert_eq!(state.next(0, 100), Err(ProviderError::InvalidResponse));
}

#[test]
fn rejects_jobs_from_the_previous_attempt_and_sorts_steps() {
    let fixture = r#"{
      "id": 12, "run_id": 100, "run_attempt":1, "name":"Deploy",
      "status":"in_progress", "steps":[
        {"number":3,"name":"Publish","status":"in_progress"},
        {"number":2,"name":"Prepare","status":"completed"}
      ]
    }"#;
    let earlier: GitHubJob = serde_json::from_str(fixture).unwrap();
    assert!(earlier.into_job(100, 2).is_err());
    let latest: GitHubJob =
        serde_json::from_str(&fixture.replace(r#""run_attempt":1"#, r#""run_attempt":2"#)).unwrap();
    let job = latest.into_job(100, 2).unwrap();
    assert_eq!(
        job.steps.iter().map(|step| step.number).collect::<Vec<_>>(),
        [2, 3]
    );
    let older_response: GitHubJob =
        serde_json::from_str(&fixture.replace(r#""run_attempt":1,"#, "")).unwrap();
    assert!(older_response.into_job(100, 2).is_ok());
}

#[tokio::test]
async fn untrusted_project_never_calls_origin_or_cli() {
    let root = tempfile::tempdir().unwrap();
    let project = Project {
        id: uuid::Uuid::new_v4(),
        root_path: root.path().to_path_buf(),
        name: "Fixture".into(),
        trusted: false,
    };
    assert_eq!(
        get_project_activity(&project, &|| true).await,
        Err(ProviderError::NotConfigured)
    );
    assert_eq!(
        get_actions_run_detail(&project, "5", 2, &|| true).await,
        Err(ProviderError::NotConfigured)
    );
}

#[test]
fn missing_manifest_is_not_an_empty_mapping() {
    let root = tempfile::tempdir().unwrap();
    assert!(matches!(
        read_manifest(root.path()),
        Err(ProviderError::NotConfigured)
    ));
}

#[test]
fn missing_project_folder_is_not_reported_as_unconfigured() {
    let root = tempfile::tempdir().unwrap();
    assert!(matches!(
        read_manifest(&root.path().join("gone")),
        Err(ProviderError::InvalidResponse)
    ));
}

#[test]
fn rejects_manifest_hard_link_to_a_file_outside_the_project() {
    let root = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let manifest = external.path().join("activity.json");
    let project_config = root.path().join(".devpulse");
    let bytes =
        br#"{"version":1,"rules":[{"workflow_id":"8","event":"pull_request","role":"pr_ci"}]}"#;
    fs::write(&manifest, bytes).unwrap();
    fs::create_dir(&project_config).unwrap();
    let path = project_config.join("activity.json");
    fs::write(&path, bytes).unwrap();
    assert!(read_manifest(root.path()).is_ok());
    fs::remove_file(&path).unwrap();
    fs::hard_link(&manifest, &path).unwrap();
    assert!(matches!(
        read_manifest(root.path()),
        Err(ProviderError::InvalidResponse)
    ));
}
