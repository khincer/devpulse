mod deployment;
mod deployment_cli;
mod deployment_cloud;
mod deployment_github;
mod environment;
mod folders;
mod git;
mod git_history;
mod github_activity;
mod github_pull_requests;
mod local_monitors;
mod sqlite;
mod terraform_discovery;
mod terraform_preview;
mod terraform_topology;
mod toolchain;

pub use deployment::CliDeploymentProvider;
pub use folders::LocalProjectRoot;
#[cfg(windows)]
pub use folders::local_drive;
pub use git::GitInspector;
pub use github_activity::{get_actions_run_detail, get_project_activity};
pub use github_pull_requests::{list_open_pull_requests, pull_request_url};
pub use local_monitors::LocalMonitorProbe;
pub use sqlite::{SharedAgentProject, SqliteProjectRepository};
pub use terraform_discovery::{TerraformModules, discover_terraform_modules};
pub use terraform_preview::LocalTerraformPlanner;
pub use terraform_topology::{
    TerraformInspection, TerraformRootStatus, inspect_terraform_project, inspect_terraform_root,
    inspect_terraform_topology,
};

pub use environment::{EnvEntry, EnvFileSummary, ProjectEnvReport, inspect_project_env};
pub use toolchain::{CliProbeState, CliToolStatus, inspect_toolchain};

mod fake_sessions;
pub use fake_sessions::FakeSessionProvider;
