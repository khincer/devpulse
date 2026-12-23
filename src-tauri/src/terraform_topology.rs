use devpulse_adapters::{TerraformModules, discover_terraform_modules, inspect_terraform_topology};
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

#[tauri::command]
#[specta::specta]
pub(crate) async fn list_terraform_modules(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<TerraformModules, CoreError> {
    let _activity = state.lock_activity(project_id).await;
    let project = state.project(project_id).await?;
    if !project.trusted {
        return Err(CoreError::NotTrusted);
    }
    tokio::task::spawn_blocking(move || discover_terraform_modules(&project.root_path))
        .await
        .map_err(|_| CoreError::InvalidProjectFolder)?
}
