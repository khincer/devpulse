import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CodingSession, SessionCursor, SessionEvent } from "../desktop";
import { CodingSessions } from "./CodingSessions";

const backend = vi.hoisted(() => ({
  sessions: [] as CodingSession[],
  snapshotSeq: 1,
  events: [] as SessionEvent[],
  pageFailure: null as Error | null,
  actionFailure: null as Error | null,
  stops: [] as string[],
  resumes: [] as string[],
  resuming: null as ((error: Error) => void) | null,
  holdResume: false,
}));
vi.mock("../desktop", () => ({ desktop: {
  getSessionGrant: async () => ({ project_id: "p", generation: "g", root: "D:/fixture" }),
  listCodingSessions: async () => structuredClone(backend.sessions),
  getSessionSnapshot: async () => ({
    session: structuredClone(backend.sessions[0]), approvals: [],
    cursor: {
      log_id: "l", session_id: "s", schema_version: 1,
      after_seq: String(backend.snapshotSeq), as_of_seq: String(backend.snapshotSeq),
    },
  }),
  getSessionEvents: async (_p: string, cursor: SessionCursor) => {
    if (backend.pageFailure) throw backend.pageFailure;
    const high = String(backend.events.length);
    return {
      events: backend.events.filter((item) => Number(item.seq) > Number(cursor.after_seq)),
      cursor: { ...cursor, after_seq: high, as_of_seq: high },
      has_more: false,
    };
  },
  stopCodingSession: async (_p: string, _s: string, key: string) => {
    backend.stops.push(key);
    if (backend.actionFailure) throw backend.actionFailure;
    backend.resuming?.(Object.assign(new Error("Session information is unavailable."), { code: "unavailable" }));
    backend.sessions[0].state = "interrupted";
  },
  resumeSimulatedSession: async (_p: string, _s: string, key: string) => {
    backend.resumes.push(key);
    if (backend.actionFailure) throw backend.actionFailure;
    if (backend.holdResume) {
      Object.assign(backend.sessions[0], { state: "starting", run_id: "r2" });
      await new Promise((_resolve, reject) => { backend.resuming = reject; });
    }
    backend.sessions[0].state = "awaiting_approval";
  },
} }));

function record(payload: SessionEvent["payload"]) {
  const seq = String(backend.events.length + 1);
  backend.events.push({
    id: `event-${seq}`, project_id: "p", session_id: "s", run_id: "r", seq, schema_version: 1,
    operation_id: null, causation_id: null, occurred_at: "2026-12-22T12:00:00Z", payload,
  });
}
beforeEach(() => {
  Object.assign(backend, { snapshotSeq: 1, events: [], pageFailure: null, actionFailure: null, stops: [], resumes: [], resuming: null, holdResume: false });
  backend.sessions = [{
    id: "s", project_id: "p", run_id: "r", provider: "fake", external_id: null, root: "D:/fixture",
    grant_generation: "g", revision: 1, state: "awaiting_approval", outcome: "none",
  }];
  record({ type: "session_created" });
});
afterEach(cleanup);

function mount() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><CodingSessions projectId="p" sessionId="s" /></QueryClientProvider>);
  return client;
}
const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;

it("does not create a session when browsing saved history", async () => {
  backend.sessions = [];
  const client = new QueryClient();
  render(<QueryClientProvider client={client}><CodingSessions projectId="p" /></QueryClientProvider>);
  expect(await screen.findByText(/No sessions yet/)).toBeTruthy();
  expect(screen.getByText(/edits only a private temporary file/)).toBeTruthy();
});

it("applies activity newer than the snapshot to the displayed state", async () => {
  record({ type: "state_changed", state: "idle", outcome: "succeeded" });
  mount();
  await screen.findByText("State: awaiting approval · Outcome: none");
  await userEvent.click(button("Load activity"));
  expect(await screen.findByText("State: idle · Outcome: succeeded", { selector: "p" })).toBeTruthy();
  expect(screen.getByText("Session created")).toBeTruthy();
});

it("loads activity recorded after the history was fully read", async () => {
  const client = mount();
  await screen.findByText(/^State:/);
  await userEvent.click(button("Load activity"));
  await screen.findByText("Session created");
  expect(button("Load newer activity").disabled).toBe(true);
  record({ type: "recovery_blocked", code: "provider_unavailable" });
  backend.snapshotSeq = 2;
  await client.invalidateQueries({ queryKey: ["session-snapshot"] });
  await waitFor(() => expect(button("Load newer activity").disabled).toBe(false));
  await userEvent.click(button("Load newer activity"));
  expect(await screen.findByText("Recovery blocked: provider unavailable")).toBeTruthy();
});

it("keeps loaded history on a transient failure and clears it on a cursor reset", async () => {
  const client = mount();
  await screen.findByText(/^State:/);
  await userEvent.click(button("Load activity"));
  await screen.findByText("Session created");
  backend.snapshotSeq = 2;
  await client.invalidateQueries({ queryKey: ["session-snapshot"] });
  await waitFor(() => expect(button("Load newer activity").disabled).toBe(false));
  backend.pageFailure = new Error("Temporarily unavailable");
  await userEvent.click(button("Load newer activity"));
  await screen.findByText("Temporarily unavailable");
  expect(screen.getByText("Session created")).toBeTruthy();
  backend.pageFailure = Object.assign(new Error("Activity history changed."), { code: "cursor_reset" });
  await userEvent.click(button("Load newer activity"));
  await screen.findByText("Activity history changed.");
  expect(screen.queryByText("Session created")).toBeNull();
});

it("retains the stop key after a lost response and replaces it after a conflict", async () => {
  mount();
  await screen.findByText(/^State:/);
  backend.actionFailure = new Error("Lost response");
  await userEvent.click(button("Stop session"));
  await screen.findByText("Lost response");
  backend.actionFailure = Object.assign(new Error("Changed"), { code: "conflict" });
  await userEvent.click(button("Stop session"));
  await screen.findByText("Changed");
  backend.actionFailure = null;
  await userEvent.click(button("Stop session"));
  await screen.findByText("State: interrupted · Outcome: none");
  expect(backend.stops[1]).toBe(backend.stops[0]);
  expect(backend.stops[2]).not.toBe(backend.stops[0]);
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("heading", { name: "Session activity" })));
});

it("offers stop only for active sessions and resume only for settled ones", async () => {
  mount();
  await screen.findByText(/^State:/);
  await userEvent.type(screen.getByLabelText("Resume prompt"), "Continue");
  expect(button("Stop session").disabled).toBe(false);
  expect(button("Resume simulated session").disabled).toBe(true);
  await userEvent.click(button("Stop session"));
  await screen.findByText("State: interrupted · Outcome: none");
  await waitFor(() => expect(button("Resume simulated session").disabled).toBe(false));
  expect(button("Stop session").disabled).toBe(true);
  await userEvent.click(button("Resume simulated session"));
  await screen.findByText("State: awaiting approval · Outcome: none");
  expect(backend.resumes[0]).not.toBe(backend.stops[0]);
});

it("stops a session while its resume is still pending, without reporting a failure", async () => {
  backend.sessions[0].state = "interrupted";
  backend.holdResume = true;
  const client = mount();
  await screen.findByText(/^State:/);
  await userEvent.type(screen.getByLabelText("Resume prompt"), "Continue");
  await userEvent.click(button("Resume simulated session"));
  expect(button("Stop session").disabled).toBe(true);
  await client.invalidateQueries({ queryKey: ["session-snapshot"] });
  await waitFor(() => expect(button("Stop session").disabled).toBe(false));
  await userEvent.click(button("Stop session"));
  await screen.findByText("State: interrupted · Outcome: none");
  await screen.findByText("You stopped this run before it finished starting.");
  expect(screen.queryByRole("alert")).toBeNull();
  expect(backend.stops).toHaveLength(1);
});
