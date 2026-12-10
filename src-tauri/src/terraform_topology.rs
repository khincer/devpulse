use devpulse_adapters::inspect_terraform_topology;
use devpulse_core::{CoreError, TerraformTopology};
use tauri::State;
use uuid::Uuid;

use crate::runtime::AppState;

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_terraform_topology(
    state: State<'_, AppState>,
    project_id: Uuid,
    module_dir: Option<String>,
) -> Result<TerraformTopology, CoreError> {
    let _activity = state.lock_activity(project_id).await;
    let project = state.project(project_id).await?;
    if !project.trusted {
        return Err(CoreError::NotTrusted);
    }
    inspect_terraform_topology(&project.root_path, module_dir.as_deref()).await
}
