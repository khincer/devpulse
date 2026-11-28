mod domain;
mod error;
mod ports;
mod redactor;
mod scheduler;
mod service;
mod snapshot_diff;

pub use domain::{GitStatusReport, Project, ProjectSnapshot};
pub use error::CoreError;
pub use ports::{ProjectRepository, ProjectRootResolver, VcsInspector};
pub use redactor::SecretRedactor;
pub use scheduler::{Clock, ScheduledTask, Scheduler, SystemClock};
pub use service::ProjectService;
pub use snapshot_diff::SnapshotDiff;
