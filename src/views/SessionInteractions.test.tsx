import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TaskSessions } from "./TaskSessions";

const simulation = vi.hoisted(() => ({
  trusted: true, enabled: false, loseResponse: false, conflict: false, keys: [] as string[],
  sessions: [] as {id: string; task: string; state: string; outcome: string}[],
  operations: new Map<string, string>(),
}));
vi.mock("../desktop", () => ({desktop: {
  listProjects: async () => [{id: "p", name: "Fixture", root_path: "D:/fixture", trusted: simulation.trusted}],
  getSessionGrant: async () => simulation.enabled ? {project_id: "p", generation: "g", root: "D:/fixture"} : null,
  setSessionEnabled: async (_p: string, enabled: boolean) => {simulation.enabled = enabled;},
  listCodingSessions: async (_p: string, task: string | null) => simulation.sessions.filter(s => !task || s.task === task),
  startSimulatedSession: async (_p: string, task: string, key: string) => {
    simulation.keys.push(key);
    if (simulation.conflict) {
      simulation.conflict = false;
      throw Object.assign(new Error("Outcome unknown"), {code: "conflict"});
    }
    if (!simulation.operations.has(key)) {
      const id = `session-${simulation.sessions.length + 1}`;
      simulation.operations.set(key, id);
      simulation.sessions.push({id, task, state: "awaiting_approval", outcome: "none"});
    }
    if (simulation.loseResponse) {
      simulation.loseResponse = false;
      throw new Error("The reply was lost. Retry the same request.");
    }
    return simulation.sessions.find(s => s.id === simulation.operations.get(key));
  },
}}));
beforeEach(() => {
  simulation.trusted = true;
  simulation.enabled = false;
  simulation.loseResponse = false;
  simulation.conflict = false;
  simulation.keys = [];
  simulation.sessions = [];
  simulation.operations.clear();
});
afterEach(cleanup);
function mount(task = "t") {
  const client = new QueryClient({defaultOptions: {queries: {retry: false}}});
  const view = (id: string) => <QueryClientProvider client={client}><TaskSessions projectId="p" taskId={id} /></QueryClientProvider>;
  return {rendered: render(view(task)), view};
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
  expect(screen.getByText("Folder: D:/fixture")).toBeTruthy();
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
  simulation.sessions = [{id: "session-1", task: "t", state: "idle", outcome: "succeeded"}];
  const open = vi.fn();
  const client = new QueryClient({defaultOptions: {queries: {retry: false}}});
  render(<QueryClientProvider client={client}><TaskSessions projectId="p" taskId="t" onOpenSession={open} /></QueryClientProvider>);
  await userEvent.click(await screen.findByRole("button", {name: "Open activity for session-1"}));
  expect(open).toHaveBeenCalledWith("session-1");
});
