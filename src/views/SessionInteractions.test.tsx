import { readFileSync } from "node:fs";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TaskSessions } from "./TaskSessions";

const simulation = vi.hoisted(() => ({
  trusted: true, enabled: false, loseResponse: false, conflict: false, keys: [] as string[],
  sessions: [] as {id: string; run_id: string; task: string; state: string; outcome: string}[],
  operations: new Map<string, string>(),
  pendingStart: false, stopFails: false, release: null as ((error: Error | null) => void) | null, stops: [] as string[],
  usedStops: new Set<string>(), startError: null as Error | null,
}));
vi.mock("../desktop", () => ({desktop: {
  listProjects: async () => [{id: "p", name: "Fixture", root_path: "\\\\?\\D:\\fixture", trusted: simulation.trusted}],
  getSessionGrant: async () => simulation.enabled ? {project_id: "p", generation: "g", root: "D:/fixture"} : null,
  setSessionEnabled: async (_p: string, provider: string, enabled: boolean, version: number) => {
    expect([provider, version]).toEqual(["fake", 0]);
    simulation.enabled = enabled;
  },
  listCodingSessions: async (_p: string, task: string | null) => simulation.sessions.filter(s => !task || s.task === task),
  startCodingSession: async (_p: string, task: string, provider: string, key: string) => {
    expect(provider).toBe("fake");
    simulation.keys.push(key);
    if (simulation.startError) throw simulation.startError;
    if (simulation.conflict) {
      simulation.conflict = false;
      throw Object.assign(new Error("Outcome unknown"), {code: "conflict"});
    }
    if (!simulation.operations.has(key)) {
      const id = `session-${simulation.sessions.length + 1}`;
      simulation.operations.set(key, id);
      simulation.sessions.push({
        id, run_id: `run-${id}`, task, state: simulation.pendingStart ? "starting" : "awaiting_approval", outcome: "none",
      });
    }
    if (simulation.pendingStart) {
      const error = await new Promise<Error | null>((resolve) => { simulation.release = resolve; });
      if (error) throw error;
    }
    if (simulation.loseResponse) {
      simulation.loseResponse = false;
      throw new Error("The reply was lost. Retry the same request.");
    }
    return simulation.sessions.find(s => s.id === simulation.operations.get(key));
  },
  stopCodingSession: async (_p: string, id: string, key: string) => {
    simulation.stops.push(id);
    // A stop whose outcome is unknown is never sent again under the same key.
    if (simulation.usedStops.has(key)) throw Object.assign(new Error("This session changed."), {code: "conflict"});
    simulation.usedStops.add(key);
    if (simulation.stopFails) throw Object.assign(new Error("Stop was not confirmed."), {code: "unavailable"});
    const session = simulation.sessions.find(s => s.id === id);
    // The backend fails an interrupted start before the stop itself returns.
    simulation.release?.(Object.assign(new Error("Session information is unavailable."), {code: "unavailable"}));
    await Promise.resolve();
    if (session) Object.assign(session, {state: "interrupted", outcome: "cancelled"});
  },
}}));
beforeEach(() => {
  simulation.trusted = true;
  simulation.enabled = false;
  simulation.loseResponse = false;
  simulation.conflict = false;
  simulation.keys = [];
  Object.assign(simulation, {pendingStart: false, stopFails: false, release: null, stops: [], startError: null});
  simulation.usedStops.clear();
  simulation.sessions = [];
  simulation.operations.clear();
});
afterEach(cleanup);
function mount(task = "t") {
  const client = new QueryClient({defaultOptions: {queries: {retry: false}}});
  const view = (id: string) => <QueryClientProvider client={client}><TaskSessions projectId="p" taskId={id} /></QueryClientProvider>;
  return {rendered: render(view(task)), view, client};
}

it("requires separate project opt-in and a reviewed prompt before starting", async () => {
  const user = userEvent.setup();
  mount();
  await screen.findByText("No linked sessions.");
  const start = screen.getByRole("button", {name: "Start simulated session"});
  expect(start.hasAttribute("disabled")).toBe(true);
  expect(screen.queryByLabelText("Initial prompt")).toBeNull();
  await user.click(screen.getByRole("button", {name: "Enable simulated sessions"}));
  await waitFor(() => expect(start.hasAttribute("disabled")).toBe(false));
  await user.click(start);
  expect(screen.getByText("Folder: D:\\fixture")).toBeTruthy();
  expect(simulation.sessions).toHaveLength(0);
  await user.type(screen.getByLabelText("Initial prompt"), "Review the staging blocker");
  await user.click(screen.getByRole("button", {name: "Confirm simulated start"}));
  expect(await screen.findByText(/awaiting approval.*session-1/)).toBeTruthy();
});

it("retries a lost start response without creating a second session", async () => {
  const user = userEvent.setup();
  simulation.enabled = true;
  simulation.loseResponse = true;
  mount();
  await screen.findByText("No linked sessions.");
  await user.click(screen.getByRole("button", {name: "Start simulated session"}));
  await user.type(screen.getByLabelText("Initial prompt"), "Inspect safely");
  await user.click(screen.getByRole("button", {name: "Confirm simulated start"}));
  await screen.findByText("The reply was lost. Retry the same request.");
  expect((screen.getByLabelText("Initial prompt") as HTMLTextAreaElement).value).toBe("Inspect safely");
  await user.click(screen.getByRole("button", {name: "Confirm simulated start"}));
  expect(await screen.findByText(/awaiting approval.*session-1/)).toBeTruthy();
  expect(screen.queryByText(/awaiting approval.*session-2/)).toBeNull();
});

it("does not carry an unsent prompt into another task", async () => {
  const user = userEvent.setup();
  simulation.enabled = true;
  const {rendered, view} = mount();
  await screen.findByText("No linked sessions.");
  await user.click(screen.getByRole("button", {name: "Start simulated session"}));
  await user.type(screen.getByLabelText("Initial prompt"), "Private draft for the first task");
  rendered.rerender(view("other-task"));
  await screen.findByText("No linked sessions.");
  expect(screen.queryByLabelText("Initial prompt")).toBeNull();
  expect(simulation.sessions).toHaveLength(0);
});

it("does not enable sessions for an untrusted folder", async () => {
  simulation.trusted = false;
  mount();
  await screen.findByText("Trust this folder before enabling simulated sessions.");
  expect(screen.getByRole("button", {name: "Enable simulated sessions"}).hasAttribute("disabled")).toBe(true);
  expect(screen.getByRole("button", {name: "Start simulated session"}).hasAttribute("disabled")).toBe(true);
});

it("uses a new request key after a conflict and returns focus to the start action", async () => {
  const user = userEvent.setup();
  simulation.enabled = true;
  simulation.conflict = true;
  mount();
  await screen.findByText("No linked sessions.");
  await user.click(screen.getByRole("button", {name: "Start simulated session"}));
  await user.type(screen.getByLabelText("Initial prompt"), "Inspect safely");
  await user.click(screen.getByRole("button", {name: "Confirm simulated start"}));
  await screen.findByText("Outcome unknown");
  await user.click(screen.getByRole("button", {name: "Confirm simulated start"}));
  await screen.findByText(/awaiting approval.*session-1/);
  expect(simulation.keys[0]).not.toBe(simulation.keys[1]);
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", {name: "Start simulated session"})));
});

it("explains why an over-long prompt cannot start", async () => {
  simulation.enabled = true;
  mount();
  await screen.findByText("No linked sessions.");
  await userEvent.click(screen.getByRole("button", {name: "Start simulated session"}));
  fireEvent.change(screen.getByLabelText("Initial prompt"), {target: {value: "x".repeat(8001)}});
  expect(screen.getByRole("alert").textContent).toMatch(/8,000/);
  expect(screen.getByRole("button", {name: "Confirm simulated start"}).hasAttribute("disabled")).toBe(true);
});

it("opens the activity of a linked session", async () => {
  simulation.sessions = [{id: "session-1", run_id: "r", task: "t", state: "idle", outcome: "succeeded"}];
  const open = vi.fn();
  const client = new QueryClient({defaultOptions: {queries: {retry: false}}});
  render(<QueryClientProvider client={client}><TaskSessions projectId="p" taskId="t" onOpenSession={open} /></QueryClientProvider>);
  await userEvent.click(await screen.findByRole("button", {name: "Open activity for session-1"}));
  expect(open).toHaveBeenCalledWith("session-1");
});

/** Leaves a start waiting for the provider, as the backend announces it. */
async function pendingStart() {
  const user = userEvent.setup();
  simulation.enabled = true;
  simulation.pendingStart = true;
  const {client} = mount();
  await screen.findByText("No linked sessions.");
  await user.click(screen.getByRole("button", {name: "Start simulated session"}));
  await user.type(screen.getByLabelText("Initial prompt"), "Inspect safely");
  await user.click(screen.getByRole("button", {name: "Confirm simulated start"}));
  await client.invalidateQueries({queryKey: ["coding-sessions"]});
  const stop = await screen.findByRole("button", {name: "Stop session session-1"}) as HTMLButtonElement;
  return {user, stop, client};
}

it("stops a session while its start is still pending, without reporting a failure", async () => {
  const {user, stop} = await pendingStart();
  const confirm = screen.getByRole("button", {name: "Confirm simulated start"});
  expect(confirm.matches(":disabled")).toBe(true);
  expect(stop.disabled).toBe(false);
  await user.click(stop);
  expect(await screen.findByText(/interrupted.*cancelled.*session-1/)).toBeTruthy();
  expect(await screen.findByText("You stopped this start before it finished.")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
  expect(simulation.stops).toEqual(["session-1"]);
  expect(screen.queryByRole("button", {name: "Stop session session-1"})).toBeNull();
  // The prompt is kept, and trying again is a new request.
  await waitFor(() => expect(confirm.matches(":disabled")).toBe(false));
  simulation.pendingStart = false;
  await user.click(confirm);
  await screen.findByText(/awaiting approval.*session-2/);
  expect(simulation.keys[1]).not.toBe(simulation.keys[0]);
  expect(screen.queryByText("You stopped this start before it finished.")).toBeNull();
});

it("reports a stop that failed and keeps both actions usable", async () => {
  const {user, stop} = await pendingStart();
  simulation.stopFails = true;
  await user.click(stop);
  await screen.findByText("Stop was not confirmed.");
  await waitFor(() => expect(stop.disabled).toBe(false));
  await act(async () => simulation.release?.(new Error("The start failed.")));
  await screen.findByText("The start failed.");
  expect(screen.getByText("Stop was not confirmed.")).toBeTruthy();
  expect(screen.queryByText("You stopped this start before it finished.")).toBeNull();
  // The next click is a new stop, not a repeat of the one that was never confirmed.
  simulation.stopFails = false;
  await user.click(stop);
  await screen.findByText(/interrupted.*cancelled.*session-1/);
  expect(screen.queryByText("Stop was not confirmed.")).toBeNull();
  expect(simulation.stops).toHaveLength(2);
});

it("does not let an earlier stop hide why a later start failed", async () => {
  const {user, stop, client} = await pendingStart();
  await user.click(stop);
  await screen.findByText("You stopped this start before it finished.");
  simulation.sessions = [];
  await client.invalidateQueries({queryKey: ["coding-sessions"]});
  await screen.findByText("No linked sessions.");
  simulation.startError = new Error("The folder is not available.");
  await user.click(screen.getByRole("button", {name: "Confirm simulated start"}));
  await screen.findByText("The folder is not available.");
  expect(screen.queryByText("You stopped this start before it finished.")).toBeNull();
});

it("keeps focus in the panel after the last running session is stopped", async () => {
  // jsdom focuses hidden elements, so the real styles decide whether a browser could.
  const style = document.createElement("style");
  style.textContent = readFileSync("src/views/ProjectPlan.css", "utf8");
  document.head.append(style);
  try {
    simulation.enabled = true;
    simulation.sessions = [{id: "only", run_id: "r", task: "t", state: "running", outcome: "none"}];
    const client = new QueryClient({defaultOptions: {queries: {retry: false}}});
    render(<QueryClientProvider client={client}><TaskSessions projectId="p" taskId="t" /></QueryClientProvider>);
    await userEvent.click(await screen.findByRole("button", {name: "Stop session only"}));
    await screen.findByText(/interrupted.*cancelled.*only/);
    await waitFor(() => expect(document.activeElement).not.toBe(document.body));
    const focused = document.activeElement!;
    expect(focused.childElementCount).toBe(0);
    expect(getComputedStyle(focused).display).not.toBe("none");
  } finally {
    style.remove();
  }
});

it("does not move focus away from where the user went during a start", async () => {
  await pendingStart();
  const link = screen.getByLabelText("Link local session");
  link.focus();
  await act(async () => simulation.release?.(null));
  await waitFor(() => expect(screen.queryByLabelText("Initial prompt")).toBeNull());
  expect(document.activeElement).toBe(link);
});

const follows = (first: Element, second: Element) =>
  Boolean(first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING);

it("keeps running sessions beside the start controls and finished ones at the bottom", async () => {
  simulation.enabled = true;
  simulation.sessions = [
    {id: "a-done", run_id: "r1", task: "t", state: "idle", outcome: "succeeded"},
    {id: "z-running", run_id: "r2", task: "t", state: "running", outcome: "none"},
  ];
  const client = new QueryClient({defaultOptions: {queries: {retry: false}}});
  render(<QueryClientProvider client={client}><TaskSessions projectId="p" taskId="t" onOpenSession={vi.fn()} /></QueryClientProvider>);
  await screen.findByText("Active sessions");
  await userEvent.click(screen.getByRole("button", {name: "Start simulated session"}));
  const order = [
    screen.getByRole("button", {name: "Start simulated session"}),
    screen.getByText("Active sessions"),
    screen.getByRole("button", {name: "Open activity for z-running"}),
    screen.getByRole("button", {name: "Stop session z-running"}),
    screen.getByLabelText("Initial prompt"),
    screen.getByLabelText("Link local session"),
    screen.getByRole("button", {name: "Open activity for a-done"}),
  ];
  order.slice(1).forEach((item, index) => expect(follows(order[index], item)).toBe(true));
  expect(screen.getAllByText(/· z-running$/, {selector: "li"})).toHaveLength(1);
  expect(screen.getAllByText(/· a-done$/, {selector: "li"})).toHaveLength(1);
  expect(screen.queryByRole("button", {name: "Stop session a-done"})).toBeNull();
  expect(screen.queryByText("No linked sessions.")).toBeNull();
});

it("confirms a stopped start where the user clicked and keeps focus there", async () => {
  const {user, stop} = await pendingStart();
  await user.click(stop);
  const status = await screen.findByText("You stopped this start before it finished.");
  await screen.findByText(/interrupted.*cancelled.*session-1/);
  expect(screen.queryByText("Active sessions")).toBeNull();
  expect(screen.queryByText("No linked sessions.")).toBeNull();
  expect(follows(screen.getByRole("button", {name: "Start simulated session"}), status)).toBe(true);
  expect(follows(status, screen.getByLabelText("Initial prompt"))).toBe(true);
  await waitFor(() => expect(document.activeElement).toBe(status.parentElement));
});

it("keeps the consent of each provider apart", async () => {
  const {client} = mount();
  await screen.findByText("No linked sessions.");
  const other = ["session-grant", "p", "claude"];
  client.setQueryData(other, null);
  await userEvent.click(screen.getByRole("button", {name: "Enable simulated sessions"}));
  await waitFor(() => expect(client.getQueryData(["session-grant", "p", "fake"])).toMatchObject({generation: "g"}));
  expect(client.getQueryState(other)?.isInvalidated).toBe(false);
});
