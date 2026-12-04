use chrono::{TimeZone, Utc};
use devpulse_core::{
    ActionsJob, ActionsRunRef, ActionsStep, ActivityManifest, ActivityStatus, RunEvidence,
    classify_activity,
};

const CONFIG: &str = r#"{"version":1,"rules":[
  {"workflow_id":"42","event":"pull_request","role":"pr_ci"},
  {"workflow_id":"42","event":"push","role":"deployment","job":"Rollout",
   "step":"Release","branches":{"main":"Main","staging":"Staging"},
   "environments":{"production":"Main","staging":"Staging"}}
]}"#;

fn run(id: u64, event: &str, state: &str) -> RunEvidence {
    RunEvidence {
        run: ActionsRunRef {
            run_id: id.to_string(),
            attempt: 2,
            workflow_name: "Delivery".into(),
            pr_number: (event == "pull_request").then_some(17),
        },
        workflow_id: 42,
        event: event.into(),
        branch: Some("main".into()),
        status: state.into(),
        started_at: Utc.timestamp_opt(id as i64, 0).unwrap(),
        jobs: None,
        environments: vec![],
    }
}

fn rollout(step_status: &str) -> ActionsJob {
    ActionsJob {
        name: "Rollout".into(),
        status: "in_progress".into(),
        steps: vec![ActionsStep {
            number: 1,
            name: "Release".into(),
            status: step_status.into(),
        }],
    }
}

#[test]
fn uses_workflow_id_and_event() {
    let manifest = ActivityManifest::parse(CONFIG.as_bytes()).unwrap();
    let pr = run(5, "pull_request", "in_progress");
    assert_eq!(
        classify_activity(&manifest.rules, std::slice::from_ref(&pr)),
        ActivityStatus::PrCi { run: pr.run }
    );
    assert_eq!(
        classify_activity(
            &manifest.rules,
            &[run(6, "workflow_dispatch", "in_progress")]
        ),
        ActivityStatus::Idle
    );
}

#[test]
fn ranks_observed_rollout_and_reports_conflicts() {
    let manifest = ActivityManifest::parse(CONFIG.as_bytes()).unwrap();
    let mut deployment = run(1, "push", "in_progress");
    deployment.jobs = Some(vec![rollout("in_progress")]);
    deployment.environments = vec!["staging".into()];
    let queued = run(2, "push", "queued");
    let pr = run(3, "pull_request", "in_progress");
    let incomplete = run(8, "push", "in_progress");

    assert_eq!(
        classify_activity(
            &manifest.rules,
            &[queued, pr, incomplete, deployment.clone()]
        ),
        ActivityStatus::Deploying {
            run: deployment.run,
            target: None,
            step: Some("Release".into())
        }
    );
}

#[test]
fn missing_job_or_step_evidence_is_not_deployment_ci() {
    let manifest = ActivityManifest::parse(CONFIG.as_bytes()).unwrap();
    let mut deployment = run(9, "push", "in_progress");
    assert_eq!(
        classify_activity(&manifest.rules, std::slice::from_ref(&deployment)),
        ActivityStatus::Unavailable
    );
    deployment.jobs = Some(vec![ActionsJob {
        steps: vec![],
        ..rollout("queued")
    }]);
    assert_eq!(
        classify_activity(&manifest.rules, std::slice::from_ref(&deployment)),
        ActivityStatus::Unavailable
    );
    deployment.jobs = Some(vec![rollout("pending")]);
    assert_eq!(
        classify_activity(&manifest.rules, std::slice::from_ref(&deployment)),
        ActivityStatus::DeploymentCi {
            run: deployment.run
        }
    );
}

#[test]
fn job_only_mapping_does_not_guess_the_active_step() {
    let manifest =
        ActivityManifest::parse(CONFIG.replace(r#""step":"Release","#, "").as_bytes()).unwrap();
    let mut deployment = run(7, "push", "in_progress");
    deployment.jobs = Some(vec![ActionsJob {
        steps: vec![],
        ..rollout("in_progress")
    }]);
    assert_eq!(
        classify_activity(&manifest.rules, std::slice::from_ref(&deployment)),
        ActivityStatus::Deploying {
            run: deployment.run,
            target: Some("Main".into()),
            step: None
        }
    );
}

#[test]
fn validates_manifest_before_reading_actions() {
    for invalid in [
        CONFIG.replace(r#""event":"push""#, r#""event":"pull_request""#),
        CONFIG.replace(
            r#""event":"pull_request""#,
            r#""event":"workflow_dispatch""#,
        ),
        CONFIG.replace(r#""version":1"#, r#""version":2"#),
        CONFIG.replace(r#""42""#, r#""0""#),
        CONFIG.replace(r#""role":"pr_ci""#, r#""role":"pr_ci","job":"Rollout""#),
        CONFIG.replace(r#""job":"Rollout""#, r#""job":""#),
        format!("{CONFIG}{:32768}", ""),
    ] {
        assert!(
            ActivityManifest::parse(invalid.as_bytes()).is_err(),
            "{invalid}"
        );
    }
}
