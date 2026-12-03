use async_trait::async_trait;
use devpulse_core::{
    DeployProvider, DeploymentProvider, DeploymentRecord, Project, ProjectRootResolver,
    ProviderError,
};

use crate::{LocalProjectRoot, deployment_cloud, deployment_github};

#[derive(Debug, Clone, Copy, Default)]
pub struct CliDeploymentProvider;

impl CliDeploymentProvider {
    pub fn discover() -> Self {
        Self
    }
}

#[async_trait]
impl DeploymentProvider for CliDeploymentProvider {
    async fn fetch(
        &self,
        project: &Project,
        provider: DeployProvider,
    ) -> Result<Vec<DeploymentRecord>, ProviderError> {
        let root = LocalProjectRoot
            .resolve(&project.root_path)
            .await
            .map_err(|_| ProviderError::NotConfigured)?;
        if root != project.root_path {
            return Err(ProviderError::NotConfigured);
        }

        match provider {
            DeployProvider::Gh => deployment_github::fetch(&root).await,
            DeployProvider::Vercel | DeployProvider::Railway | DeployProvider::Aws => {
                deployment_cloud::fetch(project, provider).await
            }
        }
    }
}
