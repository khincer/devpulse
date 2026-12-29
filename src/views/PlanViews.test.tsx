import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, createEvent, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { MilestoneInput, ProjectMilestone, ProjectPlan as Plan, ProjectTask, TaskInput } from "../desktop";
import { ProjectPlan } from "./ProjectPlan";

const store = vi.hoisted(() => ({
  plan: { tasks: [], milestones: [] } as Plan, saves: [] as unknown[][], failure: "", hold: null as Promise<void> | null,
}));
vi.mock("../desktop", () => ({ desktop: {
  getProjectPlan: async () => structuredClone(store.plan),
  getSessionGrant: async () => null, listCodingSessions: async () => [], listProjects: async () => [],
  saveProjectTask: async (project: string, id: string, revision: number, input: TaskInput) => {
    store.saves.push([project, id, revision, input]);
    await store.hold;
    if (store.failure) throw new Error(store.failure);
    const old = store.plan.tasks.find((t) => t.id === id)!;
    const saved = { ...old, revision: revision + 1, input: { ...input, reminder: input.status === "done" ? null : input.reminder } };
    store.plan.tasks = store.plan.tasks.map((t) => t.id === id ? saved : t);
    return structuredClone(saved);
  },
  deleteProjectTask: async (_project: string, id: string) => {
    store.plan.tasks = store.plan.tasks.filter((t) => t.id !== id);
  },
  deleteProjectMilestone: async (_project: string, id: string) => {
    if (store.failure) throw new Error(store.failure);
    store.plan.milestones = store.plan.milestones.filter((m) => m.id !== id);
    store.plan.tasks.forEach((t) => { if (t.input.milestone_id === id) t.input.milestone_id = null; });
  },
} }));

const task = (title: string, input: Partial<TaskInput> = {}): ProjectTask => ({
  id: title, project_id: "p", revision: 3, created_at: "2026-12-22T12:00:00Z", updated_at: "2026-12-22T12:00:00Z",
  input: { title, details: "", status: "todo", due_date: null, milestone_id: null, reminder: null, ...input },
});
const milestone = (title: string, position: number, input: Partial<MilestoneInput> = {}): ProjectMilestone => ({
  id: title, project_id: "p", revision: 1, input: { title, target_date: null, state: "planned", position, ...input },
});
/** Same shape as the Playroom project: 24 tasks, four milestones, and no milestone dates. */
function playroom(): Plan {
  const sizes = { Foundation: 5, "First playable": 11, Expansion: 6, "Family pilot": 2 };
  return {
    // Stored out of order, because position decides the order.
    milestones: Object.keys(sizes).map((title, index) => milestone(title, index)).reverse(),
    tasks: Object.entries(sizes).flatMap(([title, size]) => Array.from({ length: size }, (_, index) =>
      task(`${title} ${index + 1}`, { milestone_id: title, status: title === "First playable" && index === 0 ? "done" : "todo" }))),
  };
}
const button = <T extends HTMLElement = HTMLElement>(name: string) => screen.getByRole<T>("button", { name });
const chips = (root: Element) => [...root.querySelectorAll(".status-chip")].map((chip) => chip.textContent);
const milestoneRow = (title: string) => screen.getByRole("heading", { level: 2, name: title }).closest("li")!;

beforeEach(() => {
  localStorage.clear();
  store.plan = playroom();
  store.saves = [];
  store.failure = "";
  store.hold = null;
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

async function mount(projectId = "p", selectedTaskId?: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const view = render(<QueryClientProvider client={client}>
    <ProjectPlan projectId={projectId} selectedTaskId={selectedTaskId} />
  </QueryClientProvider>);
  await waitFor(() => expect(screen.queryByText("Loading plan…")).toBeNull());
  return { user: userEvent.setup(), ...view };
}

it("starts Roadmap with every milestone collapsed, in order, with its own status and task progress", async () => {
  const { user } = await mount();
  await user.click(button("Roadmap"));
  expect(screen.getAllByRole("heading", { level: 2 }).map((item) => item.textContent))
    .toEqual(["Foundation", "First playable", "Expansion", "Family pilot"]);
  for (const [title, done, total] of [["Foundation", 0, 5], ["First playable", 1, 11], ["Expansion", 0, 6], ["Family pilot", 0, 2]] as const) {
    const row = within(milestoneRow(title));
    expect(row.getByText(`${done}/${total} tasks done`)).toBeTruthy();
    expect(row.getByText("Planned")).toBeTruthy();
    const bar = row.getByRole<HTMLProgressElement>("progressbar", { name: `Tasks done in ${title}` });
    expect([bar.value, bar.max]).toEqual([done, total]);
    expect(row.getByRole("button", { name: title }).getAttribute("aria-expanded")).toBe("false");
    expect(row.queryByText(/Target/)).toBeNull();
  }
  expect(screen.queryByText("Foundation 1")).toBeNull();
});

it("reveals a milestone's tasks with status chips and opens details without leaving Roadmap", async () => {
  const { user } = await mount();
  await user.click(button("Roadmap"));
  await user.click(button("First playable"));
  expect(button("First playable").getAttribute("aria-expanded")).toBe("true");
  const list = screen.getByRole("list", { name: "Tasks in First playable" });
  expect(within(list).getAllByRole("listitem")).toHaveLength(11);
  expect(chips(list).slice(0, 2)).toEqual(["Done", "To do"]);
  await user.click(button("First playable 1 Done"));
  const panel = screen.getByRole("dialog", { name: "First playable 1" });
  expect(chips(panel)).toEqual(["Done"]);
  await user.click(button("Close details"));
  expect(document.activeElement).toBe(button("First playable 1 Done"));

  await user.click(button("Tasks"));
  await user.click(button("Roadmap"));
  expect(screen.getByRole("list", { name: "Tasks in First playable" })).toBeTruthy();
  await user.click(button("First playable"));
  expect(screen.queryByRole("list", { name: "Tasks in First playable" })).toBeNull();
});

it("says when a milestone has no tasks and shows a target date only when one is set", async () => {
  store.plan = { tasks: [], milestones: [
    milestone("Empty", 0, { state: "done" }), milestone("Dated", 1, { target_date: "2027-01-15" }),
  ] };
  const { user } = await mount();
  await user.click(button("Roadmap"));
  const empty = within(milestoneRow("Empty"));
  expect(empty.getByText("No tasks yet")).toBeTruthy();
  expect(empty.getByText("Done")).toBeTruthy();
  expect(empty.queryByRole("progressbar")).toBeNull();
  expect(empty.queryByRole("button", { name: "Empty" })).toBeNull();
  expect(milestoneRow("Empty").querySelector("time")).toBeNull();
  expect(milestoneRow("Dated").querySelector("time")!.dateTime).toBe("2027-01-15");
});

it("keeps a milestone and returns focus to its menu when deleting it fails", async () => {
  const { user } = await mount();
  await user.click(button("Roadmap"));
  store.failure = "This item changed. Reload and try again.";
  vi.spyOn(window, "confirm").mockReturnValue(true);
  await user.click(button("More actions for Expansion"));
  await user.click(screen.getByRole("menuitem", { name: "Delete milestone" }));
  expect((await screen.findByRole("alert")).textContent).toBe(store.failure);
  await waitFor(() => expect(document.activeElement).toBe(button("More actions for Expansion")));
  expect(milestoneRow("Expansion")).toBeTruthy();
});

const lane = (name: string) => screen.getByRole("region", { name });
const laneTitles = (name: string) => within(lane(name)).queryAllByRole("listitem").map((item) => item.id.replace(/^task-/, ""));
const boardCounts = () => screen.getAllByRole("region", { name: /^(To do|In progress|Blocked|Done) \d+$/ })
  .map((item) => within(item).getByRole("heading").textContent);
const listCounts = () => within(screen.getByRole("group", { name: "Status filter" })).getAllByRole("button")
  .slice(1).map((item) => item.textContent);

function dragEvent(type: "dragStart" | "dragOver" | "drop" | "dragEnd", target: Element) {
  const event = createEvent[type](target, { dataTransfer: { setData: () => undefined, effectAllowed: "", dropEffect: "" } });
  fireEvent(target, event);
  return event;
}
function drag(title: string, to: string) {
  dragEvent("dragStart", document.getElementById(`task-${title}`)!);
  const over = dragEvent("dragOver", lane(to));
  if (over.defaultPrevented) dragEvent("drop", lane(to));
  const card = document.getElementById(`task-${title}`);
  if (card) dragEvent("dragEnd", card);
  return over.defaultPrevented;
}
async function moveByKeyboard(user: ReturnType<typeof userEvent.setup>, title: string, from: string, key: string) {
  button(`Move ${title}, now ${from}`).focus();
  await user.keyboard(`{Enter}${key}{Enter}`);
}

const full: Partial<TaskInput> = {
  details: "Keep these notes.", due_date: "2027-01-04", milestone_id: "m",
  reminder: { at: "2027-01-05T09:00:00-06:00", zone: "America/Managua", offset_minutes: -360 },
};
function smallPlan() {
  store.plan = {
    milestones: [milestone("Beta", 0)].map((item) => ({ ...item, id: "m" })),
    tasks: [task("Write docs", full), task("Fix login", { status: "in_progress" }), task("Ship build")],
  };
}

it("shows every task once, in four counted lanes, with compact cards and no status chip", async () => {
  smallPlan();
  await mount();
  expect(boardCounts()).toEqual(["To do 2", "In progress 1", "Blocked 0", "Done 0"]);
  expect(laneTitles("To do 2")).toEqual(["Write docs", "Ship build"]);
  const card = document.getElementById("task-Write docs")!;
  expect(within(card).getByText("Beta")).toBeTruthy();
  expect(card.querySelector("time")!.dateTime).toBe("2027-01-04");
  expect(within(card).queryByText("Keep these notes.")).toBeNull();
  expect(document.getElementById("task-Ship build")!.querySelector("time")).toBeNull();
  expect(chips(document.body)).toEqual([]);
});

it("opens the task drawer from a card, and from a reminder link", async () => {
  smallPlan();
  const { user, unmount } = await mount();
  await user.click(button("Write docs"));
  expect(within(screen.getByRole("dialog", { name: "Write docs" })).getByText("Keep these notes.")).toBeTruthy();
  await user.click(button("Close details"));
  expect(document.activeElement).toBe(button("Write docs"));
  unmount();
  await mount("p", "Fix login");
  await user.click(within(await screen.findByRole("dialog", { name: "Fix login" })).getByRole("button", { name: "Close details" }));
  expect(document.activeElement).toBe(button("Fix login"));
});

it("shares search and milestone filters between Board and List, with matching counts", async () => {
  store.plan.tasks.push(task("Unplanned chore", { status: "blocked" }));
  const { user } = await mount();
  expect(boardCounts()).toEqual(["To do 23", "In progress 0", "Blocked 1", "Done 1"]);
  await user.click(button("List"));
  expect(listCounts()).toEqual(["To do 23", "In progress 0", "Blocked 1", "Done 1"]);

  await user.selectOptions(screen.getByLabelText("Filter by milestone"), "First playable");
  expect(within(screen.getByLabelText("Filter by milestone")).getAllByRole("option").map((item) => item.textContent))
    .toEqual(["All milestones", "Foundation", "First playable", "Expansion", "Family pilot", "No milestone"]);
  await user.type(screen.getByLabelText("Search task titles"), " PLAYABLE 1 ");
  expect(screen.getByText("3 of 25 tasks")).toBeTruthy();
  expect(listCounts()).toEqual(["To do 2", "In progress 0", "Blocked 0", "Done 1"]);
  await user.click(button("Board"));
  expect(boardCounts()).toEqual(["To do 2", "In progress 0", "Blocked 0", "Done 1"]);
  expect(laneTitles("To do 2")).toEqual(["First playable 10", "First playable 11"]);
  expect(laneTitles("Done 1")).toEqual(["First playable 1"]);

  await user.click(button("Clear filters"));
  expect(boardCounts()).toEqual(["To do 23", "In progress 0", "Blocked 1", "Done 1"]);
  expect(document.activeElement).toBe(screen.getByLabelText("Search task titles"));
  expect(screen.queryByRole("button", { name: "Clear filters" })).toBeNull();
  await user.selectOptions(screen.getByLabelText("Filter by milestone"), "No milestone");
  expect(boardCounts()).toEqual(["To do 0", "In progress 0", "Blocked 1", "Done 0"]);
  await user.click(button("Roadmap"));
  expect(screen.getByText("1/11 tasks done")).toBeTruthy();
});

it("does not let List's status filter hide lanes on the Board", async () => {
  const { user } = await mount();
  await user.click(button("List"));
  await user.click(button("Done 1"));
  expect(screen.getByText("1 of 24 tasks")).toBeTruthy();
  await user.click(button("Board"));
  expect(boardCounts()).toEqual(["To do 23", "In progress 0", "Blocked 0", "Done 1"]);
  expect(screen.queryByRole("button", { name: "Clear filters" })).toBeNull();
});

it("shows all tasks again when the filtered milestone is deleted", async () => {
  const { user } = await mount();
  await user.selectOptions(screen.getByLabelText("Filter by milestone"), "Expansion");
  expect(boardCounts()[0]).toBe("To do 6");
  await user.click(button("Roadmap"));
  vi.spyOn(window, "confirm").mockReturnValue(true);
  await user.click(button("More actions for Expansion"));
  await user.click(screen.getByRole("menuitem", { name: "Delete milestone" }));
  await waitFor(() => expect(screen.queryByRole("heading", { name: "Expansion" })).toBeNull());
  await user.click(button("Tasks"));
  expect(boardCounts()[0]).toBe("To do 23");
});

it("remembers the last view for each project", async () => {
  const first = await mount("p");
  await first.user.click(button("List"));
  first.unmount();
  const other = await mount("q");
  expect(button("Board").getAttribute("aria-pressed")).toBe("true");
  other.unmount();
  await mount("p");
  expect(button("List").getAttribute("aria-pressed")).toBe("true");
  expect(screen.getByRole("list", { name: "Tasks" })).toBeTruthy();
});

it("still switches views when storage is unavailable or holds something else", async () => {
  localStorage.setItem("devpulse:plan-view:p", "timeline");
  const { user, unmount } = await mount();
  expect(button("Board").getAttribute("aria-pressed")).toBe("true");
  unmount();
  vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("denied"); });
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("denied"); });
  await mount();
  await user.click(button("List"));
  expect(screen.getByRole("list", { name: "Tasks" })).toBeTruthy();
});

it("moves a dragged card only once the save succeeds, sending everything else unchanged", async () => {
  smallPlan();
  let release = () => {};
  store.hold = new Promise((resolve) => { release = resolve; });
  await mount();
  expect(drag("Write docs", "Blocked 0")).toBe(true);
  expect(laneTitles("To do 2")).toContain("Write docs");
  release();
  expect(await screen.findByText("“Write docs” is now Blocked.")).toBeTruthy();
  expect(laneTitles("Blocked 1")).toEqual(["Write docs"]);
  expect(store.saves).toEqual([["p", "Write docs", 3, { ...task("Write docs", full).input, status: "blocked" }]]);
});

it("ignores a drop on the same lane and drags that did not start on a card", async () => {
  smallPlan();
  await mount();
  expect(drag("Write docs", "To do 2")).toBe(false);
  expect(dragEvent("dragOver", lane("Done 0")).defaultPrevented).toBe(false);
  dragEvent("drop", lane("Done 0"));
  expect(store.saves).toEqual([]);
});

it("moves a card with the keyboard and keeps focus on it", async () => {
  smallPlan();
  const { user } = await mount();
  await moveByKeyboard(user, "Write docs", "To do", "{ArrowDown}");
  await waitFor(() => expect(document.activeElement).toBe(button("Move Write docs, now In progress")));
  expect(laneTitles("In progress 2")).toEqual(["Write docs", "Fix login"]);
  expect(store.saves).toEqual([["p", "Write docs", 3, { ...task("Write docs", full).input, status: "in_progress" }]]);
});

it("reports a cleared reminder when a card is dragged or moved to Done", async () => {
  smallPlan();
  store.plan.tasks[2] = task("Ship build", full);
  const { user } = await mount();
  drag("Write docs", "Done 0");
  expect(await screen.findByText("“Write docs” is now Done. Its reminder was cleared.")).toBeTruthy();
  await waitFor(() => expect(button<HTMLButtonElement>("Move Ship build, now To do").disabled).toBe(false));
  await moveByKeyboard(user, "Ship build", "To do", "{End}");
  expect(await screen.findByText("“Ship build” is now Done. Its reminder was cleared.")).toBeTruthy();
});

it("leaves the card in its lane and shows the error when a move fails", async () => {
  smallPlan();
  store.failure = "This item changed. Reload and try again.";
  const { user } = await mount();
  drag("Write docs", "Done 0");
  expect((await screen.findByRole("alert")).textContent).toBe(store.failure);
  expect(laneTitles("To do 2")).toEqual(["Write docs", "Ship build"]);

  store.failure = "The database is busy.";
  await moveByKeyboard(user, "Ship build", "To do", "{End}");
  await waitFor(() => expect(screen.getByRole("alert").textContent).toBe(store.failure));
  await waitFor(() => expect(document.activeElement).toBe(button("Move Ship build, now To do")));
  expect(laneTitles("To do 2")).toEqual(["Write docs", "Ship build"]);
});

it("has already returned focus when a failed move shows its error", async () => {
  smallPlan();
  store.failure = "The database is busy.";
  await mount();
  // Focus that moves any later could take a key press meant for another control.
  let focused: Element | null | undefined;
  const observer = new MutationObserver(() => {
    if (focused === undefined && screen.queryByRole("alert")) focused = document.activeElement;
  });
  observer.observe(document.body, { childList: true, subtree: true });
  drag("Write docs", "Done 0");
  await screen.findByRole("alert");
  observer.disconnect();
  expect(focused).toBe(button("Write docs"));
});

it("moves focus within the lane after a task is deleted from its drawer", async () => {
  smallPlan();
  const { user } = await mount();
  vi.spyOn(window, "confirm").mockReturnValue(true);
  await user.click(button("Write docs"));
  await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "More actions" }));
  await user.click(screen.getByRole("menuitem", { name: "Delete task" }));
  await waitFor(() => expect(document.activeElement).toBe(button("Ship build")));
});

it("keeps keyboard focus in the plan after reloading from a failed move", async () => {
  smallPlan();
  store.failure = "This item changed. Reload and try again.";
  const { user } = await mount();
  await moveByKeyboard(user, "Ship build", "To do", "{End}");
  await user.click(await screen.findByRole("button", { name: "Reload plan" }));
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  expect(document.activeElement).toBe(button("Add task"));
});
