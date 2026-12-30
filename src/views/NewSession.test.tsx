import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ClaudeReadiness, CodingSession } from "../desktop";
import { CodingSessions } from "./CodingSessions";
import { TaskSessions } from "./TaskSessions";

const ready: ClaudeReadiness = { state: "ready", version: "2.1.350", verified_version: "2.1.350" };
const backend = vi.hoisted(() => ({
  trusted: true,
  readiness: null as ClaudeReadiness | null,
  checks: 0,
  grants: new Set<string>(),
  consents: [] as unknown[][],
  starts: [] as { task: string; provider: string; key: string; prompt: string }[],
  sessions: [] as CodingSession[],
  failure: null as Error | null,
  refused: null as string | null,
  release: null as (() => void) | null,
  hold: false,
  stops: [] as string[],
  noTasks: false,
}));
vi.mock("../desktop", () => ({ desktop: {
  listProjects: async () => [{ id: "p", name: "Demo", root_path: "\\\\?\\D:\\demo", trusted: backend.trusted }],
  getProjectPlan: async () => ({ milestones: [], tasks: backend.noTasks ? [] : [
    { id: "t", input: { title: "Fix the login form" } }, { id: "u", input: { title: "Write the changelog" } },
  ] }),
  getClaudeReadiness: async () => { backend.checks += 1; return backend.readiness; },
  getSessionGrant: async (_p: string, provider: string) => backend.grants.has(provider) ? { provider } : null,
  setSessionEnabled: async (p: string, provider: string, enabled: boolean, version: number) => {
    backend.consents.push([p, provider, enabled, version]);
    if (enabled) backend.grants.add(provider); else backend.grants.delete(provider);
    return enabled ? { provider } : null;
  },
  listCodingSessions: async () => structuredClone(backend.sessions),
  listSessionTitles: async () => backend.sessions.map(({ id }) => ({ session_id: id, title: `Title of ${id}` })),
  startCodingSession: async (_p: string, task: string, provider: string, key: string, prompt: string) => {
    backend.starts.push({ task, provider, key, prompt });
    const id = `s${backend.starts.length}`;
    const session = { id, run_id: `r-${id}`, provider, root: "D:/demo", state: "starting", outcome: "none" } as CodingSession;
    if (backend.hold) {
      backend.sessions.push(session);
      await new Promise<void>((resolve) => { backend.release = resolve; });
    }
    if (backend.failure) throw backend.failure;
    if (backend.refused) return { ...session, state: "idle", outcome: "failed" };
    if (!backend.hold) backend.sessions.push(session);
    return session;
  },
  stopCodingSession: async (_p: string, id: string) => {
    backend.stops.push(id);
    const session = backend.sessions.find((item) => item.id === id);
    if (session) Object.assign(session, { state: "interrupted", outcome: "cancelled" });
    backend.failure = Object.assign(new Error("Interrupted."), { code: "unavailable" });
    backend.release?.();
  },
  getSessionSnapshot: async (_p: string, id: string) => ({
    session: backend.sessions.find((item) => item.id === id) ?? { id, state: "idle", outcome: "failed" }, approvals: [],
    cursor: { log_id: "l", session_id: id, schema_version: 3, after_seq: "0", as_of_seq: "0" },
  }),
  getSessionEvents: async (_p: string, cursor: unknown) => ({
    cursor, has_more: false,
    events: backend.refused ? [{ id: "e", payload: { type: "error_reported", message: backend.refused } }] : [],
  }),
  getSessionPrompts: async () => ({ prompts: [], has_more: false }),
  listSessionApprovals: async () => [],
} }));

beforeEach(() => {
  Object.assign(backend, {
    trusted: true, readiness: { ...ready, state: "gate_closed", version: null }, checks: 0,
    grants: new Set(["fake"]), consents: [], starts: [], sessions: [], failure: null, refused: null, release: null,
    hold: false, stops: [], noTasks: false,
  });
});
afterEach(cleanup);

const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
const prompt = () => screen.findByLabelText("Initial prompt") as Promise<HTMLTextAreaElement>;
function wrap(view: React.ReactNode) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}>{view}</QueryClientProvider>);
  return client;
}
async function openFromTask() {
  const client = wrap(<TaskSessions projectId="p" taskId="t" />);
  await screen.findByText("No linked sessions.");
  await userEvent.click(button("New session"));
  return client;
}
async function openFromSessions() {
  const client = wrap(<CodingSessions projectId="p" onOpenPlan={vi.fn()} />);
  await userEvent.click(await screen.findByRole("button", { name: "New session" }));
  return client;
}
async function review(text = "Find the bug") {
  await userEvent.type(await prompt(), text);
  await userEvent.click(button("Review"));
}
const facts = () => Object.fromEntries([...document.querySelectorAll(".session-review > div")]
  .map((row) => [row.querySelector("dt")?.textContent, row.querySelector("dd")?.textContent]));

it("shows only the simulation, without a trace of Claude, while the gate is closed", async () => {
  await openFromTask();
  await prompt();
  await waitFor(() => expect(screen.queryByText(/Checking/)).toBeNull());
  expect(backend.checks).toBe(1);
  expect(screen.getByText("Simulation")).toBeTruthy();
  expect(screen.queryAllByRole("radio")).toEqual([]);
  expect(document.body.textContent).not.toMatch(/Claude/);
});

it("does not look at Claude Code before the form is open", async () => {
  wrap(<TaskSessions projectId="p" taskId="t" />);
  await screen.findByText("No linked sessions.");
  expect(backend.checks).toBe(0);
});

it("keeps the simulation as the default provider when Claude is offered", async () => {
  backend.readiness = ready;
  await openFromTask();
  const simulation = await screen.findByRole("radio", { name: "Simulation" }) as HTMLInputElement;
  expect(simulation.checked).toBe(true);
  await review();
  await userEvent.click(button("Start session"));
  await waitFor(() => expect(backend.starts).toMatchObject([{ task: "t", provider: "fake", prompt: "Find the bug" }]));
});

it("offers no prompt and no start until Claude is ready and allowed", async () => {
  backend.readiness = { ...ready, state: "not_signed_in" };
  await openFromTask();
  await userEvent.click(await screen.findByRole("radio", { name: "Claude" }));
  await screen.findByText(/isn't signed in/);
  expect(screen.queryByLabelText("Initial prompt")).toBeNull();
  expect(screen.queryByRole("button", { name: /Review|Start session/ })).toBeNull();

  backend.readiness = ready;
  await userEvent.click(button("Check again"));
  const allow = await screen.findByRole("button", { name: "Allow Claude in this project" });
  expect(screen.queryByLabelText("Initial prompt")).toBeNull();
  await userEvent.click(allow);
  await waitFor(async () => expect(document.activeElement).toBe(await prompt()));
  expect(backend.consents).toEqual([["p", "claude", true, 1]]);
  expect(backend.starts).toEqual([]);
});

it("reviews folder, task, agent, version, tools and prompt before Claude starts", async () => {
  backend.readiness = ready;
  backend.grants.add("claude");
  await openFromTask();
  await userEvent.click(await screen.findByRole("radio", { name: "Claude" }));
  await review();
  expect(facts()).toEqual({
    Folder: "D:\\demo", Task: "Fix the login form", Agent: "Claude", Version: "Claude Code 2.1.350",
    Tools: "Read, Glob and Grep run without asking. Edit and Write need your approval every time.",
    Prompt: "Find the bug",
  });
  expect(backend.starts).toEqual([]);
  await waitFor(() => expect(document.activeElement?.textContent).toBe("Review session"));

  await userEvent.click(button("Back"));
  expect((await prompt()).value).toBe("Find the bug");
  expect(document.activeElement).toBe(await prompt());
  await userEvent.click(button("Review"));
  await userEvent.click(button("Start session"));
  await waitFor(() => expect(backend.starts).toMatchObject([{ task: "t", provider: "claude" }]));
});

it("retries a lost response with the same key", async () => {
  await openFromTask();
  await review();
  backend.failure = new Error("The reply was lost.");
  await userEvent.click(button("Start session"));
  await screen.findByText("The reply was lost.");
  backend.failure = null;
  await userEvent.click(button("Start session"));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Start session" })).toBeNull());
  expect(backend.starts).toHaveLength(2);
  expect(backend.starts[1].key).toBe(backend.starts[0].key);
});

it("shows why Devpulse did not start a session, and tries again as a new request", async () => {
  await openFromTask();
  await review();
  backend.refused = "Claude is already working in this project. Wait until it is done, or stop it first.";
  await userEvent.click(button("Start session"));
  expect((await screen.findByRole("alert")).textContent).toBe(backend.refused);
  await waitFor(() => expect(document.activeElement).toBe(button("Start session")));
  backend.refused = null;
  await userEvent.click(button("Start session"));
  await waitFor(() => expect(backend.starts).toHaveLength(2));
  expect(backend.starts[1].key).not.toBe(backend.starts[0].key);
});

it("announces a slow start and cannot start twice", async () => {
  backend.hold = true;
  await openFromTask();
  await review();
  const form = button("Start session").closest("form")!;
  await userEvent.dblClick(button("Start session"));
  fireEvent.submit(form);
  expect((await screen.findByText(/This can take up to 20 seconds/)).getAttribute("role")).toBe("status");
  expect(button("Starting…").matches(":disabled")).toBe(true);
  expect(backend.starts).toHaveLength(1);
  await act(async () => backend.release?.());
  await waitFor(() => expect(document.activeElement).toBe(button("New session")));
});

it.each([["a task", openFromTask], ["Sessions", openFromSessions]])(
  "offers no provider for an untrusted folder, opened from %s", async (_name, open) => {
    backend.trusted = false;
    backend.readiness = ready;
    if (open === openFromTask) {
      wrap(<TaskSessions projectId="p" taskId="t" />);
      await screen.findByText("No linked sessions.");
      expect(button("New session").disabled).toBe(true);
    } else await open();
    expect(await screen.findByText("Trust this folder in Project settings before you start a session.")).toBeTruthy();
    expect(screen.queryByText("Simulation")).toBeNull();
    expect(screen.queryAllByRole("radio")).toEqual([]);
    expect(screen.queryByLabelText("Initial prompt")).toBeNull();
    expect(backend.checks).toBe(0);
  });

it.each([["a task", openFromTask], ["Sessions", openFromSessions]])(
  "returns focus to the opener on Cancel, opened from %s", async (_name, open) => {
    await open();
    await userEvent.type(await prompt(), "Never mind");
    await userEvent.click(button("Cancel"));
    expect(screen.queryByLabelText("Initial prompt")).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(button("New session")));
    expect(backend.starts).toEqual([]);
  });

it("starts from Sessions with a chosen task and shows the new session", async () => {
  await openFromSessions();
  await userEvent.type(await prompt(), "Draft it");
  expect(button("Review").disabled).toBe(true);
  await userEvent.selectOptions(await screen.findByLabelText("Task"), "Write the changelog");
  await userEvent.click(button("Review"));
  expect(facts()).toMatchObject({ Folder: "D:\\demo", Task: "Write the changelog", Agent: "Simulation" });
  await userEvent.click(button("Start session"));
  expect(await screen.findByRole("region", { name: "Conversation" })).toBeTruthy();
  expect(backend.starts).toMatchObject([{ task: "u", provider: "fake" }]);
  expect((screen.getByLabelText("Session") as HTMLSelectElement).value).toBe("s1");
});

it("says what to do when the project has no tasks", async () => {
  backend.noTasks = true;
  await openFromSessions();
  expect(await screen.findByText(/This project has no tasks yet/)).toBeTruthy();
  expect(screen.queryByLabelText("Initial prompt")).toBeNull();
});

it("can stop a slow start from Sessions", async () => {
  backend.hold = true;
  const client = await openFromSessions();
  await userEvent.selectOptions(await screen.findByLabelText("Task"), "Fix the login form");
  await review();
  await userEvent.click(button("Start session"));
  await act(() => client.invalidateQueries({ queryKey: ["coding-sessions"] }));
  await userEvent.click(await screen.findByRole("button", { name: "Stop this start" }));
  expect(await screen.findByText("You stopped this start before it finished.")).toBeTruthy();
  expect(backend.stops).toEqual(["s1"]);
  expect(screen.queryByRole("alert")).toBeNull();
});
