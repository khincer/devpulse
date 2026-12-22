import { commands, events } from "./bindings";
import type {
  CodexError, CoreError, PlanningError, StartupError,
  DeployProvider, GitHistoryCursor, MilestoneInput_Serialize as MilestoneInput, PullRequestCursor,
  ReminderInput, TaskInput_Serialize as TaskInput,
} from "./bindings";

export type {
  ProjectPlan_Serialize as ProjectPlan,
  ProjectTask_Serialize as ProjectTask,
  ProjectMilestone_Serialize as ProjectMilestone,
  TaskInput_Serialize as TaskInput,
  TaskStatus,
  MilestoneInput_Serialize as MilestoneInput,
  MilestoneState,
  ReminderInput,
  ReminderOccurrence_Serialize as ReminderOccurrence,
  CliToolStatus_Serialize as CliToolStatus,
  CodexConnection,
  DeployProvider,
  GitStatusReport_Serialize as GitStatusReport,
  Project,
  ProviderError,
  ProjectSnapshot_Serialize as ProjectSnapshot,
  SnapshotDiff,
} from "./bindings";

type DesktopError = CoreError | StartupError | CodexError | PlanningError;

const messages: Partial<Record<DesktopError, string>> = {
  conflict: "This item changed. Reload and try again.",
  invalid_input: "Check the text, dates, and times you entered.",
  item_not_found: "This item is no longer available.",
  invalid_project_folder: "Select an existing project folder.",
  already_registered: "This folder is already registered.",
  project_not_found: "This project is no longer registered.",
  project_folder_changed: "The project folder changed. Retry the action for the new folder.",
  not_trusted: "Trust this folder before running project commands.",
  cli_not_found: "Git was not found on PATH.",
  not_git_root: "Select the root of a Git worktree to capture a snapshot.",
  cli_execution_failed: "Git could not read this worktree.",
  cli_timeout: "Git did not respond in time.",
  git_history_changed: "Git history changed. Reload the graph to continue.",
  storage: "Devpulse could not access its local database.",
  invalid_monitor_config: "Devpulse could not read valid checks from .devpulse/monitors.json.",
  activity_unavailable: "GitHub Actions activity is unavailable.",
  project_note_too_long: "Project notes cannot exceed 2,000 characters.",
  startup_unavailable: "Windows startup is available only in the installed app.",
  startup_operation_failed: "Devpulse could not access Windows startup settings.",
  startup_registration_conflict: "Another Windows startup entry already uses the Devpulse name.",
  terraform_busy: "A Terraform preview is already open or running. Wait for it to finish.",
  codex_command_failed: "Codex did not accept the change. Run the command shown below yourself.",
};

type Result<T> = { status: "ok"; data: T } | { status: "error"; error: DesktopError };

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
  getProjectPlan: (projectId: string) => unwrap(commands.getProjectPlan(projectId)),
  saveProjectTask: (projectId: string, id: string | null, expectedRevision: number | null, input: TaskInput) =>
    unwrap(commands.saveProjectTask(projectId, id, expectedRevision, input)),
  deleteProjectTask: (projectId: string, id: string, expectedRevision: number) =>
    unwrap(commands.deleteProjectTask(projectId, id, expectedRevision)),
  saveProjectMilestone: (
    projectId: string, id: string | null, expectedRevision: number | null, input: MilestoneInput,
  ) => unwrap(commands.saveProjectMilestone(projectId, id, expectedRevision, input)),
  deleteProjectMilestone: (projectId: string, id: string, expectedRevision: number) =>
    unwrap(commands.deleteProjectMilestone(projectId, id, expectedRevision)),
  listReminderInbox: () => unwrap(commands.listReminderInbox()),
  dismissReminder: (id: string) => unwrap(commands.dismissReminder(id)),
  snoozeReminder: (id: string, input: ReminderInput) => unwrap(commands.snoozeReminder(id, input)),
  onPlanningChanged: (notify: (projectId: string | null) => void) =>
    events.planningChanged.listen(({ payload }) => notify(payload.project_id)),
  listProjects: () => unwrap(commands.listProjects()),
  registerProject: () => unwrap(commands.registerProject()),
  relocateProject: (projectId: string) => unwrap(commands.relocateProject(projectId)),
  setProjectTrust: (projectId: string, trusted: boolean) =>
    unwrap(commands.setProjectTrust(projectId, trusted)),
  getProjectAgentSharing: (projectId: string) => unwrap(commands.getProjectAgentSharing(projectId)),
  setProjectAgentSharing: (projectId: string, shared: boolean) =>
    unwrap(commands.setProjectAgentSharing(projectId, shared)),
  captureSnapshot: (projectId: string) => unwrap(commands.captureSnapshot(projectId)),
  listSnapshots: (projectId: string) => unwrap(commands.listSnapshots(projectId)),
  compareSnapshots: (projectId: string, previousId: string, currentId: string) =>
    unwrap(commands.compareSnapshots(projectId, previousId, currentId)),
  getGitHistory: (projectId: string, cursor: GitHistoryCursor | null) =>
    unwrap(commands.getGitHistory(projectId, cursor)),
  getGitChanges: (projectId: string) => unwrap(commands.getGitChanges(projectId)),
  listOpenPullRequests: (projectId: string, cursor: PullRequestCursor | null) =>
    unwrap(commands.listOpenPullRequests(projectId, cursor)),
  openPullRequest: async (projectId: string, number: number, expectedUrl: string) => {
    await unwrap(commands.openPullRequest(projectId, number, expectedUrl));
  },
  getProjectNote: (projectId: string) => unwrap(commands.getProjectNote(projectId)),
  saveProjectNote: (projectId: string, text: string) => unwrap(commands.saveProjectNote(projectId, text)),
  inspectEnvironment: (projectId: string) => unwrap(commands.inspectEnvironment(projectId)),
  listToolchain: () => unwrap(commands.listToolchain()),
  listDeployments: (projectId: string) => unwrap(commands.listDeployments(projectId)),
  refreshDeployments: (projectId: string, provider: DeployProvider | null) =>
    unwrap(commands.refreshDeployments(projectId, provider)),
  getProjectActivity: (projectId: string) => unwrap(commands.getProjectActivity(projectId)),
  getActionsRunDetail: (projectId: string, runId: string, attempt: number) =>
    unwrap(commands.getActionsRunDetail(projectId, runId, attempt)),
  getCodexConnection: async () => {
    try {
      return await commands.getCodexConnection();
    } catch {
      throw new Error("The desktop backend is unavailable. Open Devpulse from the Windows app.");
    }
  },
  connectCodex: () => unwrap(commands.connectCodex()),
  disconnectCodex: () => unwrap(commands.disconnectCodex()),
  getStartupState: () => unwrap(commands.getStartupState()),
  setStartupEnabled: (enabled: boolean) => unwrap(commands.setStartupEnabled(enabled)),
  listMonitorHistory: (projectId: string) => unwrap(commands.listMonitorHistory(projectId)),
  checkMonitors: (projectId: string) => unwrap(commands.checkMonitors(projectId)),
  getLocalHealth: (projectId: string) => unwrap(commands.getLocalHealth(projectId)),
  setLocalHealth: (projectId: string, url: string, expectedUrl: string | null) =>
    unwrap(commands.setLocalHealth(projectId, url, expectedUrl)),
  listTerraformRuns: (projectId: string) => unwrap(commands.listTerraformRuns(projectId)),
  previewTerraform: (projectId: string) => unwrap(commands.previewTerraform(projectId)),
  listTerraformModules: (projectId: string) => unwrap(commands.listTerraformModules(projectId)),
  getTerraformTopology: (projectId: string, moduleDir: string | null) =>
    unwrap(commands.getTerraformTopology(projectId, moduleDir)),
  getTerraformCheck: (projectId: string) => unwrap(commands.getTerraformCheck(projectId)),
  refreshAll: () => unwrap(commands.refreshAll()),
  onSnapshotCaptured: (notify: (projectId: string) => void) =>
    events.snapshotCaptured.listen(({ payload }) => notify(payload.project_id)),
  onMonitorsChecked: (notify: (projectId: string) => void) =>
    events.monitorsChecked.listen(({ payload }) => notify(payload.project_id)),
  onTerraformCheckChanged: (notify: (projectId: string) => void) =>
    events.terraformCheckChanged.listen(({ payload }) => notify(payload.project_id)),
};

export type DeploymentRecord = Awaited<ReturnType<typeof desktop.listDeployments>>[number];
export type ProviderOutcome = Awaited<ReturnType<typeof desktop.refreshDeployments>>[number];
export type MonitorRecord = Awaited<ReturnType<typeof desktop.listMonitorHistory>>[number];
export type TerraformRun = Awaited<ReturnType<typeof desktop.listTerraformRuns>>[number];
export type TerraformCheckSummary = NonNullable<Awaited<ReturnType<typeof desktop.getTerraformCheck>>>;
