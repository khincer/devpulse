use serde::Serialize;
use thiserror::Error;

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, Error, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CoreError {
    #[error("Select an existing project folder.")]
    InvalidProjectFolder,
    #[error("This folder is already registered.")]
    AlreadyRegistered,
    #[error("Project not found.")]
    ProjectNotFound,
    #[error("Stop this project's active sessions before removing it.")]
    ProjectSessionsActive,
    #[error("The project could not be removed. Its sessions were turned off.")]
    ProjectRemovalFailed,
    #[error("The project could not be removed. Its sessions may still be turned on.")]
    ProjectRemovalUnconfirmed,
    #[error("The project folder changed. Retry the action for the new folder.")]
    ProjectFolderChanged,
    #[error("Project notes cannot exceed 2,000 characters.")]
    ProjectNoteTooLong,
    #[error("Trust the project folder before running local tools.")]
    NotTrusted,
    #[error("Git is not installed or was not found on PATH.")]
    CliNotFound,
    #[error("The project folder is not a Git worktree root.")]
    NotGitRoot,
    #[error("Git status failed.")]
    CliExecutionFailed,
    #[error("Git status timed out.")]
    CliTimeout,
    #[error("Git history changed. Reload the graph to continue.")]
    GitHistoryChanged,
    #[error("The project monitor configuration is invalid.")]
    InvalidMonitorConfig,
    #[error("GitHub Actions activity is unavailable.")]
    ActivityUnavailable,
    #[error("GitHub Actions activity is not configured for this project.")]
    ActivityNotConfigured,
    #[error("A Terraform preview is already in progress.")]
    TerraformBusy,
    #[error("Choose a Terraform working directory before previewing changes.")]
    TerraformDirectoryRequired,
    #[error("The Terraform working directory is unavailable. Choose another directory.")]
    TerraformDirectoryUnavailable,
    #[error(
        "The Terraform working directory path is too long for Windows. Choose another directory."
    )]
    TerraformDirectoryTooLong,
    #[error("The Terraform working directory changed. Review it and preview again.")]
    TerraformDirectoryChanged,
    #[error("The local project database operation failed.")]
    Storage,
}
