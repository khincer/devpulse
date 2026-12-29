export type PlanView = "board" | "list";

const key = (projectId: string) => `devpulse:plan-view:${projectId}`;

/** The last view used in a project. Falls back to the board when nothing usable is saved. */
export function readPlanView(projectId: string): PlanView {
  try {
    return localStorage.getItem(key(projectId)) === "list" ? "list" : "board";
  } catch {
    return "board";
  }
}

export function savePlanView(projectId: string, view: PlanView) {
  try {
    localStorage.setItem(key(projectId), view);
  } catch {
    // The view still changes now. It just isn't remembered.
  }
}
