use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ProviderError;

pub const ACTIVITY_MANIFEST_MAX_BYTES: usize = 32 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivityManifest {
    version: u8,
    pub rules: Vec<ActivityRule>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivityRule {
    workflow_id: String,
    event: String,
    role: ActivityRole,
    job: Option<String>,
    step: Option<String>,
    #[serde(default)]
    environments: BTreeMap<String, String>,
    #[serde(default)]
    branches: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ActivityRole {
    PrCi,
    Deployment,
}

impl ActivityManifest {
    pub fn parse(bytes: &[u8]) -> Result<Self, ProviderError> {
        if bytes.len() > ACTIVITY_MANIFEST_MAX_BYTES {
            return Err(ProviderError::InvalidResponse);
        }
        let manifest: Self =
            serde_json::from_slice(bytes).map_err(|_| ProviderError::InvalidResponse)?;
        let mut pairs = HashSet::new();
        if manifest.version != 1
            || !(1..=20).contains(&manifest.rules.len())
            || manifest.rules.iter().any(|rule| {
                !rule.is_valid() || !pairs.insert((rule.workflow_id.as_str(), rule.event.as_str()))
            })
        {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(manifest)
    }

    pub fn rule(&self, workflow_id: u64, event: &str) -> Option<&ActivityRule> {
        self.rules
            .iter()
            .find(|rule| rule.matches(workflow_id, event))
    }
}

impl ActivityRule {
    pub fn matches(&self, workflow_id: u64, event: &str) -> bool {
        self.workflow_id.parse::<u64>().ok() == Some(workflow_id) && self.event == event
    }

    pub fn rollout_job(&self) -> Option<&str> {
        self.job.as_deref()
    }

    pub fn rollout_step(&self) -> Option<&str> {
        self.step.as_deref()
    }

    fn is_valid(&self) -> bool {
        self.workflow_id
            .parse::<u64>()
            .is_ok_and(|value| value > 0 && value.to_string() == self.workflow_id)
            && valid_label(&self.event)
            && self
                .event
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            && match self.role {
                ActivityRole::PrCi => {
                    matches!(self.event.as_str(), "pull_request" | "pull_request_target")
                        && self.job.is_none()
                        && self.step.is_none()
                        && self.environments.is_empty()
                        && self.branches.is_empty()
                }
                ActivityRole::Deployment => {
                    self.job.as_deref().is_some_and(valid_label)
                        && self.step.as_deref().is_none_or(valid_label)
                        && [&self.environments, &self.branches].into_iter().all(|map| {
                            map.iter()
                                .all(|(key, value)| valid_label(key) && valid_label(value))
                        })
                }
            }
    }

    fn target(&self, run: &RunEvidence) -> Option<String> {
        let branch = run
            .branch
            .as_ref()
            .and_then(|branch| self.branches.get(branch));
        if run.environments.is_empty() {
            return branch.cloned();
        }
        let mut environments = run.environments.iter();
        let target = self.environments.get(environments.next()?)?;
        if branch.is_some_and(|branch| branch != target)
            || environments.any(|item| self.environments.get(item) != Some(target))
        {
            return None;
        }
        Some(target.clone())
    }
}

fn valid_label(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= 128 && !text.chars().any(char::is_control)
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActionsRunRef {
    pub run_id: String,
    pub attempt: u32,
    pub workflow_name: String,
    pub pr_number: Option<u32>,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActionsStep {
    pub number: u32,
    pub name: String,
    pub status: String,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActionsJob {
    pub name: String,
    pub status: String,
    pub steps: Vec<ActionsStep>,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActionsRunDetail {
    pub run: ActionsRunRef,
    pub jobs: Vec<ActionsJob>,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActivityStatus {
    Idle,
    PrCi {
        run: ActionsRunRef,
    },
    DeploymentCi {
        run: ActionsRunRef,
    },
    Deploying {
        run: ActionsRunRef,
        target: Option<String>,
        step: Option<String>,
    },
    Unavailable,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActivitySnapshot {
    pub status: ActivityStatus,
    pub checked_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
pub struct RunEvidence {
    pub run: ActionsRunRef,
    pub workflow_id: u64,
    pub event: String,
    pub branch: Option<String>,
    pub status: String,
    pub started_at: DateTime<Utc>,
    pub jobs: Option<Vec<ActionsJob>>,
    pub environments: Vec<String>,
}

pub fn waiting(status: &str) -> bool {
    matches!(status, "queued" | "requested" | "waiting" | "pending")
}

pub fn classify_activity(rules: &[ActivityRule], evidence: &[RunEvidence]) -> ActivityStatus {
    let mut selected = None;
    let mut incomplete = false;
    for run in evidence {
        let Some(rule) = rules
            .iter()
            .find(|rule| rule.matches(run.workflow_id, &run.event))
        else {
            continue;
        };
        let (rank, status) = if run.status == "completed" {
            continue;
        } else if rule.role == ActivityRole::PrCi
            && (waiting(&run.status) || run.status == "in_progress")
        {
            (
                1,
                ActivityStatus::PrCi {
                    run: run.run.clone(),
                },
            )
        } else if waiting(&run.status) {
            (
                2,
                ActivityStatus::DeploymentCi {
                    run: run.run.clone(),
                },
            )
        } else if run.status == "in_progress" {
            match rollout_phase(rule, run) {
                Some(RolloutPhase::Before) => (
                    2,
                    ActivityStatus::DeploymentCi {
                        run: run.run.clone(),
                    },
                ),
                Some(RolloutPhase::Active(step)) => (
                    3,
                    ActivityStatus::Deploying {
                        run: run.run.clone(),
                        target: rule.target(run),
                        step,
                    },
                ),
                None => {
                    incomplete = true;
                    continue;
                }
            }
        } else {
            incomplete = true;
            continue;
        };

        let weight = (
            rank,
            run.started_at,
            run.run.run_id.parse::<u64>().unwrap_or_default(),
        );
        if selected
            .as_ref()
            .is_none_or(|(current, _)| weight > *current)
        {
            selected = Some((weight, status));
        }
    }
    match selected {
        Some((_, status @ ActivityStatus::Deploying { .. })) => status,
        _ if incomplete => ActivityStatus::Unavailable,
        Some((_, status)) => status,
        None => ActivityStatus::Idle,
    }
}

enum RolloutPhase {
    Before,
    Active(Option<String>),
}

fn rollout_phase(rule: &ActivityRule, run: &RunEvidence) -> Option<RolloutPhase> {
    let job_name = rule.rollout_job()?;
    let mut matching_jobs = run.jobs.as_ref()?.iter().filter(|job| job.name == job_name);
    let job = matching_jobs.next()?;
    if matching_jobs.next().is_some() {
        return None;
    }
    if waiting(&job.status) {
        return Some(RolloutPhase::Before);
    }
    if job.status != "in_progress" {
        return None;
    }
    if let Some(name) = rule.rollout_step() {
        let mut matching_steps = job.steps.iter().filter(|step| step.name == name);
        let step = matching_steps.next()?;
        if matching_steps.next().is_some() {
            return None;
        }
        return match step.status.as_str() {
            "in_progress" => Some(RolloutPhase::Active(Some(step.name.clone()))),
            status if waiting(status) => Some(RolloutPhase::Before),
            _ => None,
        };
    }
    let mut active = job.steps.iter().filter(|step| step.status == "in_progress");
    let step = active
        .next()
        .filter(|_| active.next().is_none())
        .map(|step| step.name.clone());
    Some(RolloutPhase::Active(step))
}
