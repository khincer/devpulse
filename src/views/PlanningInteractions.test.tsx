import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ProjectPlan as Plan, ProjectTask, ReminderOccurrence, TaskInput } from "../bindings";
import { ProjectPlan } from "./ProjectPlan";
import { ReminderInbox } from "./ReminderInbox";

const store = vi.hoisted(() => ({
  plans: {} as Record<string, Plan>, inbox: [] as ReminderOccurrence[],
  failure: null as string | null, opened: "",
}));
vi.mock("../desktop", () => ({ desktop: {
  getProjectPlan: async (id: string) => structuredClone(store.plans[id]),
  getSessionGrant: async () => null, listCodingSessions: async () => [], listProjects: async () => [],
  saveProjectTask: async (project: string, id: string | null, revision: number | null, input: TaskInput) => {
    if (store.failure) throw new Error(store.failure);
    const task = { id: id ?? "new-task", project_id: project, revision: (revision ?? 0) + 1,
      created_at: "2026-12-22T12:00:00Z", updated_at: "2026-12-22T12:00:00Z", input };
    store.plans[project].tasks = [...store.plans[project].tasks.filter(t => t.id !== task.id), task];
    return structuredClone(task);
  },
  deleteProjectTask: async (project: string, id: string) => {
    store.plans[project].tasks = store.plans[project].tasks.filter(t => t.id !== id);
  },
  saveProjectMilestone: async (project: string, id: string, revision: number, input: Plan["milestones"][number]["input"]) => {
    const milestone = {id, project_id: project, revision: revision + 1, input};
    store.plans[project].milestones = [milestone];
    return milestone;
  },
  deleteProjectMilestone: async (project: string, id: string) => {
    store.plans[project].milestones = [];
    store.plans[project].tasks.forEach(t => { if (t.input.milestone_id === id) t.input.milestone_id = null; });
  },
  listReminderInbox: async () => structuredClone(store.inbox),
  dismissReminder: async (id: string) => {
    if (store.failure) throw new Error(store.failure);
    store.inbox = store.inbox.filter(item => item.id !== id);
  },
  snoozeReminder: async (id: string) => {
    if (store.failure) throw new Error(store.failure);
    store.inbox = store.inbox.filter(item => item.id !== id);
    return store.plans.p.tasks[0];
  },
} }));

const task = (title: string, status: TaskInput["status"] = "todo"): ProjectTask => ({
  id: title, project_id: "p", revision: 1, created_at: "2026-12-22T12:00:00Z", updated_at: "2026-12-22T12:00:00Z",
  input: {title, details: "", status, due_date: null, milestone_id: null, reminder: null},
});
beforeEach(() => {
  for (const id of ["p", "q"]) localStorage.setItem(`devpulse:plan-view:${id}`, "list");
  store.plans = {p: {tasks: [task("Prepare staging"), task("Validate release", "done")], milestones: []}, q: {tasks: [], milestones: []}};
  store.failure = null;
  store.opened = "";
  store.inbox = [{id: "r", project_id: "p", task_id: "Prepare staging", reminder_revision: 1, title: "Prepare staging",
    scheduled_at: "2026-12-20T12:00:00Z", processed_at: "2026-12-22T12:00:00Z", acknowledged_at: null, actionable: true}];
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });
function mount(element: React.ReactNode) {
  const client = new QueryClient({defaultOptions: {queries: {retry: false}, mutations: {retry: false}}});
  return render(<QueryClientProvider client={client}>{element}</QueryClientProvider>);
}

type User = ReturnType<typeof userEvent.setup>;
async function editTask(user: User, title: string) {
  await user.click(await screen.findByRole("button", {name: `More actions for ${title}`}));
  await user.click(screen.getByRole("menuitem", {name: "Edit task"}));
}

it("retains a failed task edit and permits retry without losing the draft", async () => {
  const user = userEvent.setup();
  mount(<ProjectPlan projectId="p" />);
  await editTask(user, "Prepare staging");
  await user.clear(screen.getByLabelText("Task title"));
  await user.type(screen.getByLabelText("Task title"), "Retry staging setup");
  store.failure = "A newer revision exists. Reload before saving.";
  await user.click(screen.getByRole("button", {name: "Save task"}));
  expect(await screen.findByText(store.failure)).toBeTruthy();
  expect((screen.getByLabelText("Task title") as HTMLInputElement).value).toBe("Retry staging setup");
  store.failure = null;
  await user.click(screen.getByRole("button", {name: "Save task"}));
  expect(await screen.findByRole("button", {name: "Retry staging setup"})).toBeTruthy();
});

it("restores keyboard focus to the task action after saving or cancelling", async () => {
  const user = userEvent.setup();
  mount(<ProjectPlan projectId="p" />);
  await editTask(user, "Prepare staging");
  await user.click(screen.getByRole("button", {name: "Cancel"}));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", {name: "More actions for Prepare staging"})));
  await user.click(screen.getByRole("button", {name: "Add task"}));
  await user.type(screen.getByLabelText("Task title"), "New keyboard task");
  await user.click(screen.getByRole("button", {name: "Save task"}));
  await screen.findByRole("button", {name: "New keyboard task"});
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", {name: "Add task"})));
});

it("filters statuses and resets unsaved task drafts when switching projects", async () => {
  const user = userEvent.setup();
  const client = new QueryClient({defaultOptions: {queries: {retry: false}}});
  const view = (id: string) => <QueryClientProvider client={client}><ProjectPlan projectId={id} /></QueryClientProvider>;
  const rendered = render(view("p"));
  await screen.findByText("Prepare staging");
  await user.click(screen.getByRole("button", {name: "Blocked 0"}));
  expect(screen.queryByRole("button", {name: "Prepare staging"})).toBeNull();
  await user.click(screen.getByRole("button", {name: "Add task"}));
  await user.type(screen.getByLabelText("Task title"), "Private draft");
  rendered.rerender(view("q"));
  await screen.findByText("No tasks yet.");
  expect(screen.queryByDisplayValue("Private draft")).toBeNull();
});

it("opens the details of a task reached from a reminder and returns focus to its row", async () => {
  const user = userEvent.setup();
  mount(<ProjectPlan projectId="p" selectedTaskId="Prepare staging" />);
  const panel = await screen.findByRole("dialog", {name: "Prepare staging"});
  await user.click(within(panel).getByRole("button", {name: "Close details"}));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(document.activeElement).toBe(screen.getByRole("button", {name: "Prepare staging"}));
});

it("does not reopen the reminder's task or move focus when the plan refreshes", async () => {
  const user = userEvent.setup();
  const client = new QueryClient({defaultOptions: {queries: {retry: false}}});
  render(<QueryClientProvider client={client}><ProjectPlan projectId="p" selectedTaskId="Prepare staging" /></QueryClientProvider>);
  await user.click(await screen.findByRole("button", {name: "Close details"}));
  const filter = screen.getByRole("button", {name: "All 2"});
  filter.focus();
  store.plans.p.tasks[1].input.title = "Refreshed elsewhere";
  await client.invalidateQueries({queryKey: ["project-plan", "p"]});
  await screen.findByRole("button", {name: "Refreshed elsewhere"});
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(document.activeElement).toBe(filter);
});

it("reloads newer task data after a conflict without silently overwriting it", async () => {
  const user = userEvent.setup();
  mount(<ProjectPlan projectId="p" />);
  await editTask(user, "Prepare staging");
  store.plans.p.tasks[0].revision = 2;
  store.plans.p.tasks[0].input.title = "Updated elsewhere";
  store.failure = "A newer revision exists. Reload before saving.";
  await user.click(screen.getByRole("button", {name: "Save task"}));
  await screen.findByText(store.failure);
  await user.click(screen.getByRole("button", {name: /Reload plan/}));
  await screen.findByRole("button", {name: "Updated elsewhere"});
  expect(screen.queryByLabelText("Task title")).toBeNull();
});

it("keeps roadmap completion manual and preserves tasks when deleting a milestone", async () => {
  const user = userEvent.setup();
  store.plans.p.milestones = [{id: "m", project_id: "p", revision: 1,
    input: {title: "Release", target_date: null, state: "planned", position: 0}}];
  store.plans.p.tasks = [task("Validate release", "done")];
  store.plans.p.tasks[0].input.milestone_id = "m";
  vi.spyOn(window, "confirm").mockReturnValue(true);
  mount(<ProjectPlan projectId="p" />);
  await screen.findByText("Validate release");
  await user.click(screen.getByRole("button", {name: "Roadmap"}));
  expect(screen.getByText("Planned")).toBeTruthy();
  expect(screen.getByText("1/1 tasks done")).toBeTruthy();
  await user.click(screen.getByRole("button", {name: "More actions for Release"}));
  await user.click(screen.getByRole("menuitem", {name: "Delete milestone"}));
  await screen.findByText("No milestones yet.");
  await user.click(screen.getByRole("button", {name: "Tasks"}));
  expect(screen.getByRole("button", {name: "Validate release"})).toBeTruthy();
});

it("saves a due date and milestone without inventing a reminder", async () => {
  const user = userEvent.setup();
  store.plans.p.milestones = [{id: "m", project_id: "p", revision: 1,
    input: {title: "Release", target_date: null, state: "planned", position: 0}}];
  mount(<ProjectPlan projectId="p" />);
  await editTask(user, "Prepare staging");
  fireEvent.change(screen.getByLabelText("Due date"), {target: {value: "2026-12-30"}});
  await user.selectOptions(screen.getByLabelText("Milestone"), "m");
  await user.click(screen.getByRole("button", {name: "Save task"}));
  const row = (await screen.findByRole("button", {name: "Prepare staging"})).closest("li")!;
  expect(row.querySelector("time")!.dateTime).toBe("2026-12-30");
  expect(within(row).getByText("Release")).toBeTruthy();
  expect(store.plans.p.tasks.find(t => t.id === "Prepare staging")!.input.reminder).toBeNull();
  await user.click(screen.getByRole("button", {name: "Roadmap"}));
  expect(screen.getByText(/0\/1 tasks done/)).toBeTruthy();
});

it("keeps stale reminder errors visible and navigates to the owning task", async () => {
  const user = userEvent.setup();
  mount(<ReminderInbox onOpenTask={(p, t) => {store.opened = `${p}/${t}`;}} />);
  await user.click(await screen.findByRole("button", {name: "Open task"}));
  expect(store.opened).toBe("p/Prepare staging");
  store.failure = "This reminder changed. Reload before acting.";
  await user.click(screen.getByRole("button", {name: "Dismiss"}));
  expect(await screen.findByText(store.failure)).toBeTruthy();
  expect(screen.getByText("Prepare staging")).toBeTruthy();
  store.failure = null;
  await user.click(screen.getByRole("button", {name: "Dismiss"}));
  expect(await screen.findByText("No reminders to review.")).toBeTruthy();
});

it("snoozes an occurrence without leaving its old entry in the inbox", async () => {
  const user = userEvent.setup();
  mount(<ReminderInbox onOpenTask={() => undefined} />);
  await user.click(await screen.findByRole("button", {name: "Snooze"}));
  fireEvent.change(screen.getByLabelText("Snooze until"), {target: {value: "2027-01-12T12:00"}});
  await user.click(screen.getByRole("button", {name: "Save snooze"}));
  await waitFor(() => expect(screen.getByText("No reminders to review.")).toBeTruthy());
});
