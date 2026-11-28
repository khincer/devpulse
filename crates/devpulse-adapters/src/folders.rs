use std::path::{Path, PathBuf};

use async_trait::async_trait;
use devpulse_core::{CoreError, ProjectRootResolver};

pub struct LocalProjectRoot;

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
