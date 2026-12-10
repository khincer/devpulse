use std::path::{Path, PathBuf};

use async_trait::async_trait;
use devpulse_core::{CoreError, ProjectRootResolver};

pub struct LocalProjectRoot;

#[cfg(windows)]
pub(crate) fn local_drive(path: &Path) -> bool {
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
