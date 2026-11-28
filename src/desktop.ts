import { commands, events } from "./bindings";
import type { CoreError } from "./bindings";

export type {
  CliToolStatus_Serialize as CliToolStatus,
  GitStatusReport_Serialize as GitStatusReport,
  Project,
  SnapshotDiff,
} from "./bindings";

const messages: Partial<Record<CoreError, string>> = {
  invalid_project_folder: "Select an existing project folder.",
  already_registered: "This folder is already registered.",
  project_not_found: "This project is no longer registered.",
  not_trusted: "Trust this folder before capturing a snapshot.",
  cli_not_found: "Git was not found on PATH.",
  not_git_root: "Select the root of a Git worktree to capture a snapshot.",
  cli_execution_failed: "Git could not read this worktree.",
  cli_timeout: "Git did not respond in time.",
  storage: "Devpulse could not access its local database.",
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
  refreshAll: () => unwrap(commands.refreshAll()),
  onSnapshotCaptured: (notify: (projectId: string) => void) =>
    events.snapshotCaptured.listen(({ payload }) => notify(payload.project_id)),
};
