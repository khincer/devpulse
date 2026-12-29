#![cfg(windows)]

use std::{path::Path, sync::Arc};

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use devpulse_adapters::SqliteProjectRepository;
use devpulse_core::{
    GitStatusReport, MonitorKind, MonitorRecord, MonitorRepository, MonitorStatus, Project,
    ProjectRepository, ProjectSnapshot, TerraformCheckStatus, TerraformCheckSummary,
};
use devpulse_desktop::{
    agent_ipc::{AgentAvailability, AgentReply},
    agent_status::{get_project_status, list_projects},
};
use serde_json::json;
use tokio::sync::{Mutex, OwnedMutexGuard};
use uuid::Uuid;

async fn add_project(
    repo: &SqliteProjectRepository,
    dir: &Path,
    number: u128,
    shared: bool,
) -> Uuid {
    let id = Uuid::from_u128(number);
    repo.insert_project(&Project {
        id,
        name: format!("Project {number}"),
        root_path: dir.join(format!("PRIVATE-ROOT-MARKER-{number}")),
        trusted: true,
    })
    .await
    .unwrap();
    if shared {
        repo.set_project_agent_sharing(id, true).await.unwrap();
    }
    id
}

async fn acquire_activity() -> OwnedMutexGuard<()> {
    Arc::new(Mutex::new(())).lock_owned().await
}

#[tokio::test]
async fn discovery_pages_only_explicit_shares_in_id_order() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("db"))
        .await
        .unwrap();
    for number in (1..=53).rev() {
        add_project(&repo, temp.path(), number, number != 3).await;
    }

    let AgentReply::ListProjects(first) = list_projects(&repo, Some(100), None).await else {
        panic!("expected first page");
    };
    assert_eq!(first.projects.len(), 50);
    assert_eq!(first.projects[0].project_id, Uuid::from_u128(1).to_string());
    assert_eq!(first.projects[2].project_id, Uuid::from_u128(4).to_string());
    assert_eq!(
        first.next_cursor.as_deref(),
        Some("00000000-0000-0000-0000-000000000033")
    );
    let AgentReply::ListProjects(last) =
        list_projects(&repo, None, first.next_cursor.as_deref()).await
    else {
        panic!("expected final page");
    };
    assert_eq!(
        serde_json::to_value(last).unwrap(),
        json!({"projects": [
            {"project_id": "00000000-0000-0000-0000-000000000034", "display_name": "Project 52"},
            {"project_id": "00000000-0000-0000-0000-000000000035", "display_name": "Project 53"},
        ]})
    );
}

#[tokio::test]
async fn unauthorized_reads_do_not_read_in_memory_status_even_after_retrust_or_relocation() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("db");
    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    let private = add_project(&repo, temp.path(), 1, false).await;
    let revoked = add_project(&repo, temp.path(), 2, true).await;
    let relocated = add_project(&repo, temp.path(), 3, true).await;
    let deny_read = async || panic!("status source must not run without consent");

    repo.set_trust(revoked, false).await.unwrap();
    assert_eq!(
        get_project_status(&repo, revoked, acquire_activity, deny_read).await,
        AgentReply::ProjectUnavailable
    );
    repo.set_trust(revoked, true).await.unwrap();
    repo.relocate_project(relocated, &temp.path().join("new-folder"))
        .await
        .unwrap();
    repo.set_trust(relocated, true).await.unwrap();
    drop(repo);

    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    for id in [private, revoked, relocated, Uuid::from_u128(4)] {
        assert_eq!(
            get_project_status(
                &repo,
                id,
                async || panic!("unauthorized IDs must not wait on the activity gate"),
                deny_read,
            )
            .await,
            AgentReply::ProjectUnavailable
        );
    }
    let AgentReply::ListProjects(page) = list_projects(&repo, None, None).await else {
        panic!("expected an empty discovery page");
    };
    assert!(page.projects.is_empty());
}

#[tokio::test]
async fn a_pending_status_read_rechecks_consent_after_acquiring_the_project_gate() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("db"))
        .await
        .unwrap();
    let id = add_project(&repo, temp.path(), 1, true).await;
    let gate = Arc::new(Mutex::new(()));
    let mutation = gate.lock().await;
    let (waiting, begin_mutation) = tokio::sync::oneshot::channel();

    let request = get_project_status(
        &repo,
        id,
        async || {
            waiting.send(()).unwrap();
            gate.clone().lock_owned().await
        },
        async || panic!("status source must not run after a queued revocation"),
    );
    let revoke = async {
        begin_mutation.await.unwrap();
        repo.set_project_agent_sharing(id, false).await.unwrap();
        drop(mutation);
    };
    let (reply, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(request, revoke)
    })
    .await
    .unwrap();
    assert_eq!(reply, AgentReply::ProjectUnavailable);
}

#[tokio::test]
async fn resharing_a_relocated_project_does_not_disclose_the_previous_folders_observations() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("db"))
        .await
        .unwrap();
    let id = add_project(&repo, temp.path(), 1, true).await;
    let prior_root_observed = Utc::now();
    repo.insert_snapshot(&snapshot(id, prior_root_observed, git()))
        .await
        .unwrap();
    repo.append_monitor_history(
        id,
        &[monitor(prior_root_observed, MonitorStatus::Unhealthy)],
    )
    .await
    .unwrap();
    repo.relocate_project(id, &temp.path().join("new-folder"))
        .await
        .unwrap();
    repo.set_trust(id, true).await.unwrap();
    repo.set_project_agent_sharing(id, true).await.unwrap();

    let AgentReply::GetProjectStatus(status) =
        get_project_status(&repo, id, acquire_activity, async || Ok(None)).await
    else {
        panic!("expected an authorized status");
    };
    assert_eq!(status.git.availability, AgentAvailability::NotChecked);
    assert_eq!(status.monitors.availability, AgentAvailability::NotChecked);

    // Inserts from the new root win even if their wall clock went backwards.
    let new_root_observed = prior_root_observed - TimeDelta::seconds(5);
    let clean = GitStatusReport {
        conflicted: 0,
        ..git()
    };
    repo.insert_snapshot(&snapshot(id, new_root_observed, clean))
        .await
        .unwrap();
    repo.append_monitor_history(id, &[monitor(new_root_observed, MonitorStatus::Healthy)])
        .await
        .unwrap();
    let AgentReply::GetProjectStatus(status) =
        get_project_status(&repo, id, acquire_activity, async || Ok(None)).await
    else {
        panic!("expected an authorized status");
    };
    assert!(!status.git.summary.unwrap().dirty);
    assert_eq!(
        serde_json::to_value(status.monitors.summary).unwrap(),
        json!({"healthy": 1, "unhealthy": 0, "unavailable": 0})
    );
}

#[tokio::test]
async fn status_serializes_only_allowlisted_fields_from_saved_observations() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("db"))
        .await
        .unwrap();
    let id = add_project(&repo, temp.path(), 1, true).await;
    let now = Utc::now();
    repo.save_project_note(id, "PRIVATE-NOTE-MARKER")
        .await
        .unwrap();
    repo.insert_snapshot(&snapshot(id, now, git()))
        .await
        .unwrap();
    let records = [
        monitor(now, MonitorStatus::Unhealthy),
        monitor(now, MonitorStatus::Unavailable),
        monitor(now, MonitorStatus::Healthy),
        monitor(now - TimeDelta::minutes(3), MonitorStatus::Healthy),
    ];
    repo.append_monitor_history(id, &records).await.unwrap();
    let AgentReply::GetProjectStatus(status) =
        get_project_status(&repo, id, acquire_activity, async || {
            Ok(Some(TerraformCheckSummary {
                status: TerraformCheckStatus::Warnings,
                nested_configurations: 0,
                scan_incomplete: false,
                checked_at: now,
            }))
        })
        .await
    else {
        panic!("expected an authorized status");
    };

    let wire = serde_json::to_value(status).unwrap();
    let timestamp = now.to_rfc3339_opts(SecondsFormat::AutoSi, true);
    assert_eq!(
        wire,
        json!({
            "git": {"availability": "current", "observed_at": timestamp, "summary": {"dirty": true, "ahead": 3, "behind": 2}},
            "monitors": {"availability": "current", "observed_at": timestamp, "summary": {"healthy": 1, "unhealthy": 1, "unavailable": 1}},
            "terraform": {"availability": "current", "observed_at": timestamp, "summary": "warnings"},
        })
    );
}

#[tokio::test]
async fn absent_signals_are_not_checked() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("db"))
        .await
        .unwrap();
    let id = add_project(&repo, temp.path(), 1, true).await;
    let AgentReply::GetProjectStatus(status) =
        get_project_status(&repo, id, acquire_activity, async || Ok(None)).await
    else {
        panic!("expected an authorized status");
    };
    assert_eq!(
        serde_json::to_value(status).unwrap(),
        json!({
            "git": {"availability": "not_checked"},
            "monitors": {"availability": "not_checked"},
            "terraform": {"availability": "not_checked"},
        })
    );
}

#[tokio::test]
async fn an_unsuccessful_terraform_observation_is_unavailable_not_missing() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("db"))
        .await
        .unwrap();
    let id = add_project(&repo, temp.path(), 1, true).await;
    let now = Utc::now();
    let AgentReply::GetProjectStatus(status) =
        get_project_status(&repo, id, acquire_activity, async || {
            Ok(Some(TerraformCheckSummary {
                status: TerraformCheckStatus::Unavailable,
                nested_configurations: 0,
                scan_incomplete: false,
                checked_at: now,
            }))
        })
        .await
    else {
        panic!("expected an authorized status");
    };
    assert_eq!(
        serde_json::to_value(status.terraform).unwrap(),
        json!({
            "availability": "unavailable", "observed_at": now.to_rfc3339_opts(SecondsFormat::AutoSi, true),
        })
    );
}

#[tokio::test]
async fn detached_and_unborn_snapshots_are_not_presented_as_normal_git_status() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("db"))
        .await
        .unwrap();
    let now = Utc::now();
    let reports = [
        GitStatusReport {
            branch: None,
            ..git()
        },
        GitStatusReport {
            head: None,
            ..git()
        },
    ];
    for (number, report) in (1..).zip(reports) {
        let id = add_project(&repo, temp.path(), number, true).await;
        repo.insert_snapshot(&snapshot(id, now, report))
            .await
            .unwrap();
        let AgentReply::GetProjectStatus(status) =
            get_project_status(&repo, id, acquire_activity, async || Ok(None)).await
        else {
            panic!("expected an authorized status");
        };
        assert_eq!(status.git.availability, AgentAvailability::Unavailable);
        assert_eq!(
            status.git.observed_at,
            Some(now.to_rfc3339_opts(SecondsFormat::AutoSi, true))
        );
        assert!(status.git.summary.is_none());
    }
}

#[tokio::test]
async fn missing_upstream_or_divergence_does_not_become_zero_ahead_or_behind() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("db"))
        .await
        .unwrap();
    let now = Utc::now();
    let reports = [
        GitStatusReport {
            upstream: None,
            ..git()
        },
        GitStatusReport {
            divergence_known: false,
            ..git()
        },
    ];
    for (number, report) in (1..).zip(reports) {
        let id = add_project(&repo, temp.path(), number, true).await;
        repo.insert_snapshot(&snapshot(id, now, report))
            .await
            .unwrap();
        let AgentReply::GetProjectStatus(status) =
            get_project_status(&repo, id, acquire_activity, async || Ok(None)).await
        else {
            panic!("expected an authorized status");
        };
        assert_eq!(status.git.availability, AgentAvailability::Current);
        assert_eq!(
            serde_json::to_value(status.git.summary).unwrap(),
            json!({"dirty": true})
        );
    }
}

#[tokio::test]
async fn stale_observations_are_not_presented_as_current() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("db"))
        .await
        .unwrap();
    let id = add_project(&repo, temp.path(), 1, true).await;
    let now = Utc::now();
    let old = now - TimeDelta::minutes(11);
    let old_monitor = now - TimeDelta::minutes(3);
    repo.insert_snapshot(&snapshot(id, old, git()))
        .await
        .unwrap();
    repo.append_monitor_history(id, &[monitor(old_monitor, MonitorStatus::Healthy)])
        .await
        .unwrap();
    let AgentReply::GetProjectStatus(status) =
        get_project_status(&repo, id, acquire_activity, async || {
            Ok(Some(TerraformCheckSummary {
                status: TerraformCheckStatus::ConfigurationRead,
                nested_configurations: 0,
                scan_incomplete: false,
                checked_at: old,
            }))
        })
        .await
    else {
        panic!("expected an authorized status");
    };

    assert_eq!(status.git.availability, AgentAvailability::Stale);
    assert_eq!(status.terraform.availability, AgentAvailability::Stale);
    assert_eq!(
        serde_json::to_value(status.monitors).unwrap(),
        json!({
            "availability": "stale", "observed_at": old_monitor.to_rfc3339_opts(SecondsFormat::AutoSi, true),
        })
    );
}

#[tokio::test]
async fn monitors_count_only_the_eight_most_recent_observations_in_the_two_minute_window() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("db"))
        .await
        .unwrap();
    let id = add_project(&repo, temp.path(), 1, true).await;
    let now = Utc::now();
    let mut records = vec![monitor(now, MonitorStatus::Healthy)];
    records.extend(
        (1..=7).map(|seconds| monitor(now - TimeDelta::seconds(seconds), MonitorStatus::Unhealthy)),
    );
    records.push(monitor(
        now - TimeDelta::seconds(8),
        MonitorStatus::Unavailable,
    ));
    records.push(monitor(
        now - TimeDelta::minutes(3),
        MonitorStatus::Unavailable,
    ));
    repo.append_monitor_history(id, &records).await.unwrap();
    let AgentReply::GetProjectStatus(status) =
        get_project_status(&repo, id, acquire_activity, async || Ok(None)).await
    else {
        panic!("expected an authorized status");
    };
    assert_eq!(
        serde_json::to_value(status.monitors).unwrap(),
        json!({
            "availability": "current", "observed_at": now.to_rfc3339_opts(SecondsFormat::AutoSi, true),
            "summary": {"healthy": 1, "unhealthy": 7, "unavailable": 0},
        })
    );
}

fn snapshot(project_id: Uuid, captured_at: DateTime<Utc>, git: GitStatusReport) -> ProjectSnapshot {
    ProjectSnapshot {
        id: Uuid::new_v4(),
        project_id,
        captured_at,
        git,
    }
}

fn git() -> GitStatusReport {
    GitStatusReport {
        branch: Some("PRIVATE-BRANCH-MARKER".into()),
        head: Some("PRIVATE-REVISION-MARKER".into()),
        upstream: Some("PRIVATE-UPSTREAM-MARKER".into()),
        divergence_known: true,
        ahead: 3,
        behind: 2,
        conflicted: 1,
        ..Default::default()
    }
}

fn monitor(checked_at: DateTime<Utc>, status: MonitorStatus) -> MonitorRecord {
    MonitorRecord {
        name: "PRIVATE-MONITOR-NAME-MARKER".into(),
        kind: MonitorKind::Http,
        status,
        checked_at,
        http_status: Some(503),
        latency_ms: Some(987),
    }
}

#[tokio::test]
async fn nested_configuration_and_unfinished_scans_fit_the_existing_agent_contract() {
    let temp = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&temp.path().join("db"))
        .await
        .unwrap();
    let id = add_project(&repo, temp.path(), 1, true).await;
    let now = Utc::now();
    for (scan_incomplete, summary) in [(false, "no_root_configuration"), (true, "warnings")] {
        let AgentReply::GetProjectStatus(status) =
            get_project_status(&repo, id, acquire_activity, async || {
                Ok(Some(TerraformCheckSummary {
                    status: TerraformCheckStatus::NoRootConfiguration,
                    nested_configurations: 3,
                    scan_incomplete,
                    checked_at: now,
                }))
            })
            .await
        else {
            panic!("expected an authorized status");
        };
        assert_eq!(
            serde_json::to_value(status.terraform).unwrap(),
            json!({
                "availability": "current",
                "observed_at": now.to_rfc3339_opts(SecondsFormat::AutoSi, true),
                "summary": summary,
            })
        );
    }
}
