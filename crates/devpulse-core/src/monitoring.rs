use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{CoreError, Project};

pub const MONITOR_BATCH_LIMIT: usize = 8;
pub const MONITOR_HISTORY_LIMIT: usize = 500;
pub const MONITOR_NAME_LIMIT: usize = 80;

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitorKind {
    Http,
    Process,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitorStatus {
    Healthy,
    Unhealthy,
    Unavailable,
}

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorRecord {
    pub name: String,
    pub kind: MonitorKind,
    pub status: MonitorStatus,
    pub checked_at: DateTime<Utc>,
    pub http_status: Option<u16>,
    pub latency_ms: Option<u32>,
}

impl MonitorRecord {
    pub fn valid_name(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= MONITOR_NAME_LIMIT
            && name.trim() == name
            && !name.chars().any(char::is_control)
    }

    pub(crate) fn is_valid(&self) -> bool {
        Self::valid_name(&self.name)
            && match self.kind {
                MonitorKind::Http => self
                    .http_status
                    .is_none_or(|code| (100..=599).contains(&code)),
                MonitorKind::Process => self.http_status.is_none() && self.latency_ms.is_none(),
            }
    }
}

#[async_trait]
pub trait MonitorProbe: Send + Sync {
    async fn check(&self, project: &Project) -> Result<Vec<MonitorRecord>, CoreError>;
}

#[async_trait]
pub trait MonitorRepository: Send + Sync {
    async fn list_monitor_history(&self, project_id: Uuid)
    -> Result<Vec<MonitorRecord>, CoreError>;

    async fn append_monitor_history(
        &self,
        project_id: Uuid,
        records: &[MonitorRecord],
    ) -> Result<(), CoreError>;
}
