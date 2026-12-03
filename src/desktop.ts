import { commands, events } from "./bindings";
import type { CoreError, DeployProvider } from "./bindings";

export type {
  CliToolStatus_Serialize as CliToolStatus,
  DeployProvider,
  GitStatusReport_Serialize as GitStatusReport,
  Project,
  ProviderError,
  SnapshotDiff,
} from "./bindings";

const messages: Partial<Record<CoreError, string>> = {
  invalid_project_folder: "Select an existing project folder.",
  already_registered: "This folder is already registered.",
  project_not_found: "This project is no longer registered.",
  not_trusted: "Trust this folder before running project commands.",
  cli_not_found: "Git was not found on PATH.",
  not_git_root: "Select the root of a Git worktree to capture a snapshot.",
  cli_execution_failed: "Git could not read this worktree.",
  cli_timeout: "Git did not respond in time.",
  storage: "Devpulse could not access its local database.",
  invalid_monitor_config: "Devpulse could not read valid checks from .devpulse/monitors.json.",
  terraform_busy: "A Terraform preview is already open or running. Wait for it to finish.",
};

type Result<T> = { status: "ok"; data: T } | { status: "error"; error: CoreError };

async function unwrap<T>(request: Promise<Result<T>>): Promise<T> {
  let result: Result<T>;
  try {
    result = await request;
  } catch {
    throw new Error("The desktop backend is unavailable. Open Devpulse from the Windows app.");
  }
  if (result.status === "error") {
    throw new Error(messages[result.error] ?? "Devpulse could not complete this operation.");
  }
  return result.data;
}

export const desktop = {
  listProjects: () => unwrap(commands.listProjects()),
  registerProject: () => unwrap(commands.registerProject()),
  setProjectTrust: (projectId: string, trusted: boolean) =>
    unwrap(commands.setProjectTrust(projectId, trusted)),
  captureSnapshot: (projectId: string) => unwrap(commands.captureSnapshot(projectId)),
  listSnapshots: (projectId: string) => unwrap(commands.listSnapshots(projectId)),
  compareSnapshots: (projectId: string, previousId: string, currentId: string) =>
    unwrap(commands.compareSnapshots(projectId, previousId, currentId)),
  inspectEnvironment: (projectId: string) => unwrap(commands.inspectEnvironment(projectId)),
  listToolchain: () => unwrap(commands.listToolchain()),
  listDeployments: (projectId: string) => unwrap(commands.listDeployments(projectId)),
  refreshDeployments: (projectId: string, provider: DeployProvider | null) =>
    unwrap(commands.refreshDeployments(projectId, provider)),
  listMonitorHistory: (projectId: string) => unwrap(commands.listMonitorHistory(projectId)),
  checkMonitors: (projectId: string) => unwrap(commands.checkMonitors(projectId)),
  listTerraformRuns: (projectId: string) => unwrap(commands.listTerraformRuns(projectId)),
  previewTerraform: (projectId: string) => unwrap(commands.previewTerraform(projectId)),
  refreshAll: () => unwrap(commands.refreshAll()),
  onSnapshotCaptured: (notify: (projectId: string) => void) =>
    events.snapshotCaptured.listen(({ payload }) => notify(payload.project_id)),
  onMonitorsChecked: (notify: (projectId: string) => void) =>
    events.monitorsChecked.listen(({ payload }) => notify(payload.project_id)),
};

export type DeploymentRecord = Awaited<ReturnType<typeof desktop.listDeployments>>[number];
export type ProviderOutcome = Awaited<ReturnType<typeof desktop.refreshDeployments>>[number];
export type MonitorRecord = Awaited<ReturnType<typeof desktop.listMonitorHistory>>[number];
export type TerraformRun = Awaited<ReturnType<typeof desktop.listTerraformRuns>>[number];
