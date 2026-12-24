import type { MilestoneState, TaskStatus } from "../desktop";

export const taskStatuses: TaskStatus[] = ["todo", "in_progress", "blocked", "done"];
export const statusLabel: Record<TaskStatus, string> = {
  todo: "To do", in_progress: "In progress", blocked: "Blocked", done: "Done",
};
export const milestoneStates: MilestoneState[] = ["planned", "in_progress", "done"];
export const milestoneLabel: Record<MilestoneState, string> = {
  planned: "Planned", in_progress: "In progress", done: "Done",
};
