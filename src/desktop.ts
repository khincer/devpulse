import { commands, events } from "./bindings";
import type {
  Decision, DeployProvider, GitHistoryCursor, MilestoneInput_Serialize as MilestoneInput, PullRequestCursor,
  ReminderInput, SessionCursor, SessionDraft, SessionProviderKind,
  TaskInput_Serialize as TaskInput,
} from "./bindings";
import { DesktopRequestError, type DesktopErrorCode } from "./desktopError";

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
  ApprovalDetail_Serialize as ApprovalDetail,
  ApprovalRisk,
  Decision,
  SessionCursor,
  SessionDraft,
  SessionProviderKind,
  WithdrawnReason,
  ClaudeReadiness_Serialize as ClaudeReadiness,
  CliToolStatus_Serialize as CliToolStatus,
  CodexConnection,
  DeployProvider,
  GitStatusReport_Serialize as GitStatusReport,
  Project,
  ProviderError,
  ProjectSnapshot_Serialize as ProjectSnapshot,
  SnapshotDiff,
  TerraformModules,
  TerraformPreviewTarget_Serialize as TerraformPreviewTarget,
} from "./bindings";

const messages: Partial<Record<DesktopErrorCode, string>> = {
  consent_required: "Sessions with this agent aren't turned on for this project. Turn them on in New session, then try again.",
  not_found: "This session or request is no longer available.",
  unavailable: "Session information is unavailable. Reload before acting.",
  cursor_reset: "Activity history changed. Reload the session.",
  gate_closed: "Claude sessions are not available in this version of Devpulse.",
  disclosure_outdated: "What you agree to has changed. Read it again before enabling sessions.",
  recovering: "Session recovery is in progress. Try again shortly.",
  conflict: "This item changed. Reload and try again.",
  invalid_input: "Check the text, dates, and times you entered.",
  item_not_found: "This item is no longer available.",
  invalid_project_folder: "Select an existing project folder.",
  already_registered: "This folder is already registered.",
  project_not_found: "This project is no longer registered.",
  project_sessions_active: "The project wasn't removed, because Devpulse couldn't confirm that its sessions have stopped. Sessions are now turned off for this project. Stop any active ones in Sessions, then try again.",
  project_removal_failed: "The project wasn't removed. Sessions are now turned off for this project. Try again, or turn them on again in New session.",
  project_removal_unconfirmed: "The project wasn't removed, and Devpulse couldn't confirm that sessions were turned off for it. Stop any active ones in Sessions, then try again.",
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
  activity_not_configured: "GitHub Actions activity is not set up for this project.",
  project_note_too_long: "Project notes cannot exceed 2,000 characters.",
  startup_unavailable: "Windows startup is available only in the installed app.",
  startup_operation_failed: "Devpulse could not access Windows startup settings.",
  startup_registration_conflict: "Another Windows startup entry already uses the Devpulse name.",
  terraform_busy: "A Terraform preview is already open or running. Wait for it to finish.",
  terraform_directory_required: "Choose a working directory before previewing changes.",
  terraform_directory_unavailable: "That directory is missing, is outside the project, or no longer holds Terraform configuration. Choose another directory.",
  terraform_directory_too_long: "That directory's full path is too long for Windows to run Terraform in. Choose another directory, or move the project to a shorter path.",
  terraform_directory_changed: "The preview directory changed. Check it and preview again.",
  codex_command_failed: "Codex did not accept the change. Run the command shown below yourself.",
};

type Result<T> = { status: "ok"; data: T } | { status: "error"; error: DesktopErrorCode };

async function answered<T>(request: Promise<T>): Promise<T> {
  try {
    return await request;
  } catch {
    throw new Error("The desktop backend is unavailable. Open Devpulse from the Windows app.");
  }
}

async function unwrap<T>(request: Promise<Result<T>>): Promise<T> {
  const result = await answered(request);
  if (result.status === "error") {
    throw new DesktopRequestError(
      result.error, messages[result.error] ?? "Devpulse could not complete this operation.",
    );
  }
  return result.data;
}

export const desktop = {
  /** Slow: it runs the installed Claude Code. */
  getClaudeReadiness: () => answered(commands.getClaudeReadiness()),
  getSessionGrant: (projectId: string, provider: SessionProviderKind) =>
    unwrap(commands.getSessionGrant(projectId, provider)),
  /** Returns the consent that counts now, so `null` means not enabled. */
  setSessionEnabled: (projectId: string, provider: SessionProviderKind, enabled: boolean, disclosureVersion: number) =>
    unwrap(commands.setSessionEnabled(projectId, provider, enabled, disclosureVersion)),
  listCodingSessions: (projectId: string, taskId: string | null = null) =>
    unwrap(commands.listCodingSessions(projectId, taskId)),
  linkTaskSession: (projectId: string, taskId: string, sessionId: string) =>
    unwrap(commands.linkTaskSession(projectId, taskId, sessionId)),
  startCodingSession: (
    projectId: string, taskId: string, provider: SessionProviderKind, key: string, prompt: string,
  ) => unwrap(commands.startCodingSession(projectId, taskId, provider, key, prompt)),
  resumeCodingSession: (projectId: string, sessionId: string, key: string, prompt: string) =>
    unwrap(commands.resumeCodingSession(projectId, sessionId, key, prompt)),
  stopCodingSession: (projectId: string, sessionId: string, key: string) =>
    unwrap(commands.stopCodingSession(projectId, sessionId, key)),
  /** Fails with `not_found` if it is already deleted. */
  deleteCodingSession: (projectId: string, sessionId: string) =>
    unwrap(commands.deleteCodingSession(projectId, sessionId)),
  getSessionSnapshot: (projectId: string, sessionId: string) =>
    unwrap(commands.getSessionSnapshot(projectId, sessionId)),
  getSessionEvents: (projectId: string, cursor: SessionCursor, limit = 100) =>
    unwrap(commands.getSessionEvents(projectId, cursor, limit)),
  getSessionPrompts: (projectId: string, sessionId: string, after: string | null, limit = 100) =>
    unwrap(commands.getSessionPrompts(projectId, sessionId, after, limit)),
  listSessionTitles: (projectId: string) => unwrap(commands.listSessionTitles(projectId)),
  listSessionApprovals: () => unwrap(commands.listSessionApprovals()),
  replySessionApproval: (
    projectId: string, sessionId: string, approvalId: string, expectedRevision: number, key: string, decision: Decision,
  ) => unwrap(commands.replySessionApproval(projectId, sessionId, approvalId, expectedRevision, key, decision)),
  onSessionsChanged: (notify: (projectId: string | null) => void) =>
    events.sessionsChanged.listen(({ payload }) => notify(payload.project_id)),
  onSessionDraft: (notify: (draft: SessionDraft) => void) =>
    events.sessionDraft.listen(({ payload }) => notify(payload)),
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
  removeProject: (projectId: string) => unwrap(commands.removeProject(projectId)),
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
  getGitCommitActivity: (projectId: string) => unwrap(commands.getGitCommitActivity(projectId)),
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
  getCodexConnection: () => answered(commands.getCodexConnection()),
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
  previewTerraform: (projectId: string, directory: string) =>
    unwrap(commands.previewTerraform(projectId, directory)),
  getTerraformTarget: (projectId: string) => unwrap(commands.getTerraformTarget(projectId)),
  selectTerraformDirectory: (projectId: string, directory: string) =>
    unwrap(commands.selectTerraformDirectory(projectId, directory)),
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
export type CodingSession = Awaited<ReturnType<typeof desktop.startCodingSession>>;
export type SessionSnapshot = Awaited<ReturnType<typeof desktop.getSessionSnapshot>>;
export type SessionPage = Awaited<ReturnType<typeof desktop.getSessionEvents>>;
export type SessionEvent = SessionPage["events"][number];
export type SessionPrompt = Awaited<ReturnType<typeof desktop.getSessionPrompts>>["prompts"][number];
export type SessionApproval = Awaited<ReturnType<typeof desktop.listSessionApprovals>>[number];
export type SessionGrant = NonNullable<Awaited<ReturnType<typeof desktop.getSessionGrant>>>;
