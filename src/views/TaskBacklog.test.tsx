import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ProjectPlan as Plan, ProjectTask, TaskInput } from "../desktop";
import { ProjectPlan } from "./ProjectPlan";

const store = vi.hoisted(() => ({ plan: { tasks: [], milestones: [] } as Plan, saves: [] as unknown[][], failure: "" }));
vi.mock("../desktop", () => ({ desktop: {
  getProjectPlan: async () => structuredClone(store.plan),
  getSessionGrant: async () => null, listCodingSessions: async () => [], listProjects: async () => [],
  saveProjectTask: async (project: string, id: string, revision: number, input: TaskInput) => {
    store.saves.push([project, id, revision, input]);
    if (store.failure) throw new Error(store.failure);
    const old = store.plan.tasks.find((t) => t.id === id)!;
    const saved = { ...old, revision: revision + 1, input: { ...input, reminder: input.status === "done" ? null : input.reminder } };
    store.plan.tasks = store.plan.tasks.map((t) => t.id === id ? saved : t);
    return structuredClone(saved);
  },
  deleteProjectTask: async (_project: string, id: string) => {
    store.plan.tasks = store.plan.tasks.filter((t) => t.id !== id);
  },
} }));

const reminder = { at: "2027-01-05T09:00:00-06:00", zone: "America/Managua", offset_minutes: -360 };
const task = (title: string, input: Partial<TaskInput> = {}): ProjectTask => ({
  id: title, project_id: "p", revision: 3, created_at: "2026-12-22T12:00:00Z", updated_at: "2026-12-22T12:00:00Z",
  input: { title, details: "", status: "todo", due_date: null, milestone_id: null, reminder: null, ...input },
});
const button = (name: string) => screen.getByRole("button", { name });
const rows = () => within(screen.getByRole("list", { name: "Tasks" })).getAllByRole("listitem");

beforeEach(() => {
  localStorage.setItem("devpulse:plan-view:p", "list");
  store.saves = [];
  store.failure = "";
  store.plan = {
    milestones: [{ id: "m", project_id: "p", revision: 1, input: { title: "Beta", target_date: null, state: "in_progress", position: 0 } }],
    tasks: [
      task("Write docs", { details: "Cover the installer.", due_date: "2026-12-30", milestone_id: "m", reminder }),
      task("Fix login", { status: "in_progress" }),
      task("Ship build", { status: "in_progress" }),
    ],
  };
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

async function mount() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><ProjectPlan projectId="p" /></QueryClientProvider>);
  await screen.findByRole("list", { name: "Tasks" });
  return userEvent.setup();
}

it("keeps rows compact and moves descriptions, reminders and sessions into the panel", async () => {
  const user = await mount();
  const row = rows()[0];
  expect(row.querySelector(".status-chip")!.textContent).toBe("To do");
  for (const text of ["Write docs", "To do", "Beta"]) expect(within(row).getByText(text)).toBeTruthy();
  expect(row.querySelector("time")!.dateTime).toBe("2026-12-30");
  expect(screen.queryByText("Cover the installer.")).toBeNull();
  expect(screen.queryByRole("region", { name: "Task coding sessions" })).toBeNull();
  expect(screen.queryByText("Delete task")).toBeNull();

  await user.click(button("Write docs"));
  const panel = screen.getByRole("dialog", { name: "Write docs" });
  expect(within(panel).getByText("Cover the installer.")).toBeTruthy();
  expect(panel.querySelector("time")!.textContent).toContain("2026");
  expect(within(panel).getByText(/America\/Managua/)).toBeTruthy();
  expect(within(panel).getByRole("region", { name: "Task coding sessions" })).toBeTruthy();
});

it("offers one primary action per section, in the page heading", async () => {
  const user = await mount();
  const primary = () => [...document.querySelectorAll(".button.primary")].map((item) => item.textContent);
  const heading = screen.getByRole("heading", { name: "Plan" }).closest("header")!;
  expect(within(heading).getByRole("button", { name: "Add task" })).toBeTruthy();
  expect(primary()).toEqual(["Add task"]);
  await user.click(button("Roadmap"));
  expect(within(heading).getByRole("button", { name: "Add milestone" })).toBeTruthy();
  expect(primary()).toEqual(["Add milestone"]);
  expect(screen.getByRole("heading", { level: 2, name: "Beta" })).toBeTruthy();
});

it("changes only the status from the row, keeping order, and returns focus", async () => {
  const user = await mount();
  button("Status of Write docs: To do").focus();
  await user.keyboard("{Enter}");
  expect(document.activeElement).toBe(screen.getByRole("menuitemradio", { name: "To do" }));
  await user.keyboard("{ArrowDown}{ArrowDown}");
  expect(store.saves).toEqual([]);
  await user.keyboard("{Enter}");
  await waitFor(() => expect(document.activeElement).toBe(button("Status of Write docs: Blocked")));
  expect(store.saves).toEqual([["p", "Write docs", 3, { ...task("Write docs", {
    details: "Cover the installer.", due_date: "2026-12-30", milestone_id: "m", reminder }).input, status: "blocked" }]]);
  expect(within(rows()[0]).getByText("Write docs")).toBeTruthy();
  expect(button("Blocked 1")).toBeTruthy();
  expect(button("To do 0")).toBeTruthy();
});

it("closes the menu with Escape without saving", async () => {
  const user = await mount();
  await user.click(button("Status of Fix login: In progress"));
  await user.keyboard("{ArrowDown}{Escape}");
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(button("Status of Fix login: In progress"));
  expect(store.saves).toEqual([]);
});

it("moves focus to the next row when a status change filters the task out", async () => {
  const user = await mount();
  await user.click(button("In progress 2"));
  await user.click(button("Status of Fix login: In progress"));
  await user.click(screen.getByRole("menuitemradio", { name: "Done" }));
  await waitFor(() => expect(document.activeElement).toBe(button("Ship build")));
  expect(screen.queryByRole("button", { name: "Fix login" })).toBeNull();
  expect(screen.getByText("“Fix login” is now Done.")).toBeTruthy();
});

it("says when marking a task done cleared its reminder", async () => {
  const user = await mount();
  await user.click(button("Status of Write docs: To do"));
  await user.click(screen.getByRole("menuitemradio", { name: "Done" }));
  expect(await screen.findByText("“Write docs” is now Done. Its reminder was cleared.")).toBeTruthy();
});

it("keeps the saved status and reports a failed change", async () => {
  const user = await mount();
  store.failure = "This item changed. Reload and try again.";
  await user.click(button("Status of Fix login: In progress"));
  await user.click(screen.getByRole("menuitemradio", { name: "Done" }));
  expect((await screen.findByRole("alert")).textContent).toBe(store.failure);
  await waitFor(() => expect(document.activeElement).toBe(button("Status of Fix login: In progress")));
});

it("offers to clear a filter that matches nothing", async () => {
  const user = await mount();
  await user.click(button("Blocked 0"));
  expect(screen.getByText("No tasks match these filters")).toBeTruthy();
  await user.click(button("Clear filters"));
  expect(rows()).toHaveLength(3);
  expect(button("All 3").getAttribute("aria-pressed")).toBe("true");
  expect(document.activeElement).toBe(button("All 3"));
});

it("opens Roadmap tasks in place and returns focus to the link", async () => {
  const user = await mount();
  await user.click(button("Roadmap"));
  expect(screen.getByText("0/1 tasks done")).toBeTruthy();
  await user.click(button("Beta"));
  await user.click(button("Write docs To do"));
  expect(within(screen.getByRole("dialog", { name: "Write docs" })).getByText("Cover the installer.")).toBeTruthy();
  await user.click(button("Close details"));
  expect(document.activeElement).toBe(button("Write docs To do"));
});

it("confirms deletion from the overflow menu and focuses the next row", async () => {
  const user = await mount();
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  await user.click(button("More actions for Write docs"));
  await user.click(screen.getByRole("menuitem", { name: "Delete task" }));
  expect(rows()).toHaveLength(3);
  confirm.mockReturnValue(true);
  await user.click(button("More actions for Write docs"));
  await user.click(screen.getByRole("menuitem", { name: "Delete task" }));
  await waitFor(() => expect(document.activeElement).toBe(button("Fix login")));
  expect(rows()).toHaveLength(2);
});

it("asks before dismissing the panel with unsaved changes", async () => {
  const user = await mount();
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  await user.click(button("Write docs"));
  await user.click(button("Edit task"));
  await user.type(screen.getByLabelText("Task title"), " today");
  const cancel = () => fireEvent(screen.getByRole("dialog"), new Event("cancel", { cancelable: true }));
  cancel();
  expect((screen.getByLabelText("Task title") as HTMLInputElement).value).toBe("Write docs today");
  confirm.mockReturnValue(true);
  cancel();
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(document.activeElement).toBe(button("Write docs"));
  expect(store.saves).toEqual([]);
});

it("keeps unsaved changes when the browser closes the panel without asking first", async () => {
  const user = await mount();
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  await user.click(button("Write docs"));
  await user.click(button("Edit task"));
  await user.type(screen.getByLabelText("Task title"), " today");
  // A repeated Escape skips the cancel event: the dialog is already closed when this fires.
  const forceClose = () => {
    const dialog = screen.getByRole<HTMLDialogElement>("dialog");
    dialog.open = false;
    button("Write docs").focus();
    fireEvent(dialog, new Event("close"));
  };
  forceClose();
  expect(confirm).toHaveBeenCalledTimes(1);
  expect(screen.getByRole<HTMLDialogElement>("dialog").open).toBe(true);
  expect((screen.getByLabelText("Task title") as HTMLInputElement).value).toBe("Write docs today");
  expect(document.activeElement).toBe(screen.getByLabelText("Task title"));
  confirm.mockReturnValue(true);
  forceClose();
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(store.saves).toEqual([]);
});

it("returns to the saved details after editing from the panel", async () => {
  const user = await mount();
  await user.click(button("Write docs"));
  await user.click(button("Edit task"));
  await user.clear(screen.getByLabelText("Details"));
  await user.type(screen.getByLabelText("Details"), "Cover upgrades.");
  await user.click(button("Save task"));
  expect(await screen.findByText("Cover upgrades.")).toBeTruthy();
  await waitFor(() => expect(document.activeElement).toBe(button("Edit task")));
});
