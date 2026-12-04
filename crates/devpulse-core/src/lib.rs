mod activity;
mod deployments;
mod domain;
mod error;
mod monitoring;
mod ports;
mod redactor;
mod scheduler;
mod service;
mod snapshot_diff;
mod terraform;

pub use activity::{
    ACTIVITY_MANIFEST_MAX_BYTES, ActionsJob, ActionsRunDetail, ActionsRunRef, ActionsStep,
    ActivityManifest, ActivitySnapshot, ActivityStatus, RunEvidence, classify_activity, waiting,
};
pub use deployments::{
    DEPLOYMENT_CACHE_LIMIT, DeployProvider, DeploymentProvider, DeploymentRecord,
    DeploymentRepository, ProviderError, ProviderOutcome,
};
pub use domain::{GitStatusReport, Project, ProjectSnapshot};
pub use error::CoreError;
pub use monitoring::{
    MONITOR_BATCH_LIMIT, MONITOR_HISTORY_LIMIT, MONITOR_NAME_LIMIT, MonitorKind, MonitorProbe,
    MonitorRecord, MonitorRepository, MonitorStatus,
};
pub use ports::{ProjectRepository, ProjectRootResolver, VcsInspector};
pub use redactor::SecretRedactor;
pub use scheduler::{Clock, ScheduledTask, Scheduler, SystemClock};
pub use service::ProjectService;
pub use snapshot_diff::SnapshotDiff;
pub use terraform::{
    TERRAFORM_HISTORY_LIMIT, TerraformCounts, TerraformOutcome, TerraformPlanner, TerraformPreview,
    TerraformRepository, TerraformRun,
};
