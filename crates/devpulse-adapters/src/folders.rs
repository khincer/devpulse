use std::path::{Path, PathBuf};

use async_trait::async_trait;
use devpulse_core::{CoreError, ProjectRootResolver, TerraformDirectoryResolver};

use crate::terraform_discovery::resolve_terraform_directory;

pub struct LocalProjectRoot;

/// Whether `path` is on a fixed or removable drive of this computer.
#[cfg(windows)]
pub fn local_drive(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;

    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    let drive = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    // The drive name is NUL-terminated and live for the Win32 call.
    matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3)
}

#[async_trait]
impl ProjectRootResolver for LocalProjectRoot {
    async fn resolve(&self, selected: &Path) -> Result<PathBuf, CoreError> {
        if !selected.is_absolute() {
            return Err(CoreError::InvalidProjectFolder);
        }
        let root = tokio::fs::canonicalize(selected)
            .await
            .map_err(|_| CoreError::InvalidProjectFolder)?;
        if root.to_str().is_none()
            || !tokio::fs::metadata(&root)
                .await
                .is_ok_and(|meta| meta.is_dir())
        {
            return Err(CoreError::InvalidProjectFolder);
        }
        Ok(root)
    }
}

#[async_trait]
impl TerraformDirectoryResolver for LocalProjectRoot {
    async fn resolve_directory(&self, root: &Path, directory: &str) -> Result<PathBuf, CoreError> {
        let (root, directory) = (root.to_owned(), directory.to_owned());
        tokio::task::spawn_blocking(move || resolve_terraform_directory(&root, &directory))
            .await
            .map_err(|_| CoreError::InvalidProjectFolder)?
    }
}
