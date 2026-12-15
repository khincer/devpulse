use std::{collections::HashMap, path::PathBuf};

use devpulse_adapters::TerraformRootStatus;
use devpulse_core::{CoreError, Project, TerraformCheckStatus, TerraformCheckSummary};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct TerraformChecks {
    entries: HashMap<Uuid, Entry>,
}

struct Entry {
    root: PathBuf,
    eligibility: Uuid,
    summary: Option<TerraformCheckSummary>,
}

impl TerraformChecks {
    /// Return the active scheduler key-to-project mapping, preserving the current eligibility
    /// period only while a trusted project retains its root.
    pub(crate) fn sync<'a>(
        &mut self,
        projects: impl IntoIterator<Item = &'a Project>,
    ) -> HashMap<Uuid, Uuid> {
        let mut previous = std::mem::take(&mut self.entries);
        projects
            .into_iter()
            .filter(|project| project.trusted)
            .map(|project| {
                let entry = previous
                    .remove(&project.id)
                    .filter(|entry| entry.root == project.root_path)
                    .unwrap_or_else(|| Entry {
                        root: project.root_path.clone(),
                        eligibility: Uuid::new_v4(),
                        summary: None,
                    });
                let key = entry.eligibility;
                self.entries.insert(project.id, entry);
                (key, project.id)
            })
            .collect()
    }

    pub(crate) fn invalidate(&mut self, project_id: Uuid) {
        self.entries.remove(&project_id);
    }

    pub(crate) fn summary(&self, project: &Project) -> Option<TerraformCheckSummary> {
        self.entries
            .get(&project.id)
            .filter(|entry| eligible(entry, project))
            .and_then(|entry| entry.summary.clone())
    }

    pub(crate) fn can_scan(&self, project: &Project, key: Uuid) -> bool {
        self.entries
            .get(&project.id)
            .is_some_and(|entry| entry.eligibility == key && eligible(entry, project))
    }

    pub(crate) fn complete(
        &mut self,
        project: &Project,
        key: Uuid,
        result: Result<TerraformRootStatus, CoreError>,
    ) -> Option<Result<(), CoreError>> {
        let entry = self
            .entries
            .get_mut(&project.id)
            .filter(|entry| entry.eligibility == key && eligible(entry, project))?;
        let status = match result {
            Ok(TerraformRootStatus::ConfigurationRead) => TerraformCheckStatus::ConfigurationRead,
            Ok(TerraformRootStatus::Warnings) => TerraformCheckStatus::Warnings,
            Ok(TerraformRootStatus::NoRootConfiguration) => {
                TerraformCheckStatus::NoRootConfiguration
            }
            Err(_) => TerraformCheckStatus::Unavailable,
        };
        entry.summary = Some(TerraformCheckSummary::new(status));
        Some(result.map(|_| ()))
    }
}

fn eligible(entry: &Entry, project: &Project) -> bool {
    project.trusted && entry.root == project.root_path
}
