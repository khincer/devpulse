use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use devpulse_adapters::SqliteProjectRepository;
use devpulse_core::{
    CoreError, MonitorRecord, MonitorStatus, ProjectSnapshot, TerraformCheckStatus,
    TerraformCheckSummary,
};
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

use crate::agent_ipc::{
    AgentAvailability, AgentGitSummary, AgentMonitorSummary, AgentProject, AgentProjectPage,
    AgentProjectStatus, AgentReply, AgentSignal, AgentTerraformSummary,
};

const PAGE_LIMIT: u32 = 50;
const OBSERVATION_MAX_AGE: TimeDelta = TimeDelta::minutes(10);
const MONITOR_MAX_AGE: TimeDelta = TimeDelta::minutes(2);
const MONITOR_LIMIT: usize = 8;

pub async fn list_projects(
    repository: &SqliteProjectRepository,
    limit: Option<u32>,
    cursor: Option<&str>,
) -> AgentReply {
    let Ok(after) = cursor.map(Uuid::parse_str).transpose() else {
        return AgentReply::Unavailable;
    };
    let limit = limit.unwrap_or(PAGE_LIMIT).clamp(1, PAGE_LIMIT);
    let Ok(mut rows) = repository
        .list_shared_agent_projects(after, limit + 1)
        .await
    else {
        return AgentReply::Unavailable;
    };
    let has_more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    let next_cursor = rows
        .last()
        .filter(|_| has_more)
        .map(|row| row.project_id.to_string());
    let projects = rows
        .into_iter()
        .map(|row| AgentProject {
            project_id: row.project_id.to_string(),
            display_name: row.display_name,
        })
        .collect();
    AgentReply::ListProjects(AgentProjectPage {
        projects,
        next_cursor,
    })
}

/// The activity gate serializes status reads with sharing, trust, and root changes.
/// The Terraform callback reads the existing observation without taking that gate again.
pub async fn get_project_status(
    repository: &SqliteProjectRepository,
    project_id: Uuid,
    acquire_activity: impl AsyncFnOnce() -> OwnedMutexGuard<()>,
    terraform: impl AsyncFnOnce() -> Result<Option<TerraformCheckSummary>, CoreError>,
) -> AgentReply {
    // Do not queue behind an active project check for a private or unknown ID.
    if let Err(denial) = require_sharing(repository, project_id).await {
        return denial.into_reply();
    }

    let _activity = acquire_activity().await;
    if let Err(denial) = require_sharing(repository, project_id).await {
        return denial.into_reply();
    }

    let (git, monitors, terraform) = tokio::join!(
        repository.get_agent_snapshot(project_id),
        repository.list_agent_monitor_observations(project_id),
        terraform(),
    );
    let now = Utc::now();
    AgentReply::GetProjectStatus(AgentProjectStatus {
        git: git_signal(git, now),
        monitors: monitor_signal(monitors, now),
        terraform: terraform_signal(terraform, now),
    })
}

enum SharingDenial {
    MissingConsent,
    Unavailable,
}

impl SharingDenial {
    fn into_reply(self) -> AgentReply {
        match self {
            Self::MissingConsent => AgentReply::ProjectUnavailable,
            Self::Unavailable => AgentReply::Unavailable,
        }
    }
}

async fn require_sharing(
    repository: &SqliteProjectRepository,
    project_id: Uuid,
) -> Result<(), SharingDenial> {
    match repository.get_project_agent_sharing(project_id).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(SharingDenial::MissingConsent),
        Err(_) => Err(SharingDenial::Unavailable),
    }
}

fn git_signal(
    source: Result<Option<ProjectSnapshot>, CoreError>,
    now: DateTime<Utc>,
) -> AgentSignal<AgentGitSummary> {
    let (report, captured_at) = match source {
        Ok(Some(snapshot)) => (snapshot.git, snapshot.captured_at),
        Ok(None) => return signal(AgentAvailability::NotChecked, None, None),
        Err(_) => return signal(AgentAvailability::Unavailable, None, None),
    };
    if report.branch.is_none() || report.head.is_none() {
        return signal(AgentAvailability::Unavailable, Some(captured_at), None);
    }

    let divergence_known = report.upstream.is_some() && report.divergence_known;
    signal(
        freshness(now, captured_at, OBSERVATION_MAX_AGE),
        Some(captured_at),
        Some(AgentGitSummary {
            dirty: report.staged > 0
                || report.unstaged > 0
                || report.untracked > 0
                || report.conflicted > 0,
            ahead: divergence_known.then_some(report.ahead),
            behind: divergence_known.then_some(report.behind),
        }),
    )
}

fn monitor_signal(
    source: Result<Vec<MonitorRecord>, CoreError>,
    now: DateTime<Utc>,
) -> AgentSignal<AgentMonitorSummary> {
    let Ok(records) = source else {
        return signal(AgentAvailability::Unavailable, None, None);
    };
    let Some(newest) = records.first().map(|record| record.checked_at) else {
        return signal(AgentAvailability::NotChecked, None, None);
    };
    let cutoff = now - MONITOR_MAX_AGE;
    if newest < cutoff {
        return signal(AgentAvailability::Stale, Some(newest), None);
    }

    let mut summary = AgentMonitorSummary {
        healthy: 0,
        unhealthy: 0,
        unavailable: 0,
    };
    // The repository orders newest first. These are observations, not a whole batch.
    for record in records
        .iter()
        .take(MONITOR_LIMIT)
        .take_while(|record| record.checked_at >= cutoff)
    {
        match record.status {
            MonitorStatus::Healthy => summary.healthy += 1,
            MonitorStatus::Unhealthy => summary.unhealthy += 1,
            MonitorStatus::Unavailable => summary.unavailable += 1,
        }
    }
    signal(AgentAvailability::Current, Some(newest), Some(summary))
}

fn terraform_signal(
    source: Result<Option<TerraformCheckSummary>, CoreError>,
    now: DateTime<Utc>,
) -> AgentSignal<AgentTerraformSummary> {
    let check = match source {
        Ok(Some(check)) => check,
        Ok(None) => return signal(AgentAvailability::NotChecked, None, None),
        Err(_) => return signal(AgentAvailability::Unavailable, None, None),
    };
    let summary = match check.status {
        TerraformCheckStatus::ConfigurationRead => AgentTerraformSummary::ConfigurationRead,
        TerraformCheckStatus::Warnings => AgentTerraformSummary::Warnings,
        // The agent contract has no value for an unfinished scan, which cannot claim absence.
        TerraformCheckStatus::NoRootConfiguration if check.scan_incomplete => {
            AgentTerraformSummary::Warnings
        }
        TerraformCheckStatus::NoRootConfiguration => AgentTerraformSummary::NoRootConfiguration,
        TerraformCheckStatus::Unavailable => {
            return signal(AgentAvailability::Unavailable, Some(check.checked_at), None);
        }
    };
    signal(
        freshness(now, check.checked_at, OBSERVATION_MAX_AGE),
        Some(check.checked_at),
        Some(summary),
    )
}

fn freshness(
    now: DateTime<Utc>,
    observed_at: DateTime<Utc>,
    max_age: TimeDelta,
) -> AgentAvailability {
    if now.signed_duration_since(observed_at) > max_age {
        AgentAvailability::Stale
    } else {
        AgentAvailability::Current
    }
}

fn signal<T>(
    availability: AgentAvailability,
    observed_at: Option<DateTime<Utc>>,
    summary: Option<T>,
) -> AgentSignal<T> {
    AgentSignal {
        availability,
        observed_at: observed_at.map(|time| time.to_rfc3339_opts(SecondsFormat::AutoSi, true)),
        summary,
    }
}
