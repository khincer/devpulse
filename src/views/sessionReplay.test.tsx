import { expect, it } from "vitest";
import type { SessionApproval, SessionEvent, SessionSnapshot } from "../desktop";
import { reduceSessionEvents } from "./sessionReplay";

const approval: SessionApproval = {
  id: "a", project_id: "p", session_id: "s", run_id: "r", revision: 1,
  provider_request_id: "request", action: "Inspect", resources: [], state: "pending", detail: null,
};

function snapshot(approvals: SessionApproval[] = []): SessionSnapshot {
  return {
    session: {
      id: "s", project_id: "p", run_id: "r", provider: "fake", external_id: null, root: "D:/fixture",
      grant_generation: "g", revision: 4, state: "running", outcome: "none", conversation_started: false,
    },
    approvals,
    cursor: {
      log_id: "l", session_id: "s", schema_version: 1,
      after_seq: "9007199254740992", as_of_seq: "9007199254740999",
    },
  };
}

function event(seq: string, payload: SessionEvent["payload"], changes: Partial<SessionEvent> = {}): SessionEvent {
  return {
    id: `event-${seq}`, project_id: "p", session_id: "s", run_id: "r", seq, schema_version: 1,
    operation_id: null, causation_id: null, occurred_at: "2026-12-22T12:00:00Z", payload, ...changes,
  };
}

const idle = { type: "state_changed", state: "idle", outcome: "succeeded" } as const;

it("keeps decimal sequence precision and accepts gaps", () => {
  const next = reduceSessionEvents(snapshot(), [event("9007199254740995", idle)]);
  expect(next.session.state).toBe("idle");
  expect(next.cursor.after_seq).toBe("9007199254740995");
});

it("counts each new event once and ignores rows the snapshot already includes", () => {
  const row = event("9007199254740993", { type: "session_created" });
  const next = reduceSessionEvents(snapshot(), [event("9007199254740992", idle), row, row]);
  expect(next.session.state).toBe("running");
  expect(next.session.revision).toBe(5);
});

it("follows a resumed session into its new run", () => {
  const next = reduceSessionEvents(snapshot(), [
    event("9007199254740993", { type: "state_changed", state: "starting", outcome: "none" }, { run_id: "r2" }),
  ]);
  expect(next.session).toMatchObject({ run_id: "r2", state: "starting", outcome: "none" });
});

it("waits for a requested approval and keeps its row once resolved", () => {
  const asked = event("9007199254740993", { type: "approval_asked", approval });
  const waiting = reduceSessionEvents(snapshot(), [asked]);
  expect(waiting.session.state).toBe("awaiting_approval");
  expect(waiting.approvals).toEqual([approval]);
  const resolved = reduceSessionEvents(waiting, [
    event("9007199254740994", { type: "approval_resolved", approval_id: "a", decision: "once" }),
    event("9007199254740995", idle),
  ]);
  expect(resolved.approvals.map((item) => item.state)).toEqual(["resolved"]);
});

it("makes a withdrawn approval unavailable without treating it as a decision", () => {
  const payload = { type: "approval_withdrawn", approval_id: "a", reason: "expired" } as const;
  const next = reduceSessionEvents(snapshot([approval]), [event("9007199254740993", payload)]);
  expect(next.approvals.map((item) => item.state)).toEqual(["unavailable"]);
});

it.each(["idle", "interrupted", "failed"] as const)("makes pending approvals unavailable when a run is %s", (state) => {
  const next = reduceSessionEvents(snapshot([approval]), [
    event("9007199254740993", { type: "state_changed", state, outcome: "cancelled" }),
  ]);
  expect(next.approvals.map((item) => item.state)).toEqual(["unavailable"]);
});

it("keeps a pending approval while the outcome is unknown", () => {
  const next = reduceSessionEvents(snapshot([approval]), [
    event("9007199254740993", { type: "state_changed", state: "unknown", outcome: "unknown" }),
  ]);
  expect(next.approvals.map((item) => item.state)).toEqual(["pending"]);
});

const detailed: SessionApproval = {
  ...approval,
  detail: {
    tool: "Edit", path: "a.txt", before: "old", after: "new", place: null, replace_all: false, creates_file: false,
    risks: [], expires_at: "2026-12-22T12:10:00Z",
  },
};

it.each<SessionEvent["payload"]>([
  { type: "approval_resolved", approval_id: "a", decision: "once" },
  { type: "approval_withdrawn", approval_id: "a", reason: "target_changed" },
  { type: "state_changed", state: "interrupted", outcome: "cancelled" },
  { type: "state_changed", state: "unknown", outcome: "unknown" },
])("drops the proposed change once nobody can answer it: %o", (payload) => {
  const [closed] = reduceSessionEvents(snapshot([detailed]), [event("9007199254740993", payload)]).approvals;
  expect(closed.state).not.toBe("pending");
  expect(closed.detail).toBeNull();
});

it("closes a Claude request that arrived as an event when the outcome is unknown", () => {
  const current = snapshot();
  current.session.provider = "claude";
  const next = reduceSessionEvents(current, [
    event("9007199254740993", { type: "approval_asked", approval }),
    event("9007199254740994", { type: "state_changed", state: "unknown", outcome: "unknown" }),
  ]);
  expect(next.approvals.map((item) => item.state)).toEqual(["unavailable"]);
});

it("remembers that the conversation exists", () => {
  const next = reduceSessionEvents(snapshot([detailed]), [event("9007199254740993", { type: "conversation_started" })]);
  expect(next.session).toMatchObject({ conversation_started: true, state: "running" });
  expect(next.approvals).toEqual([detailed]);
});

it("accepts activity without changing the run's state or approvals", () => {
  const activity: SessionEvent["payload"][] = [
    { type: "output_added", text: "Reading" },
    { type: "tool_started", call_id: "c", tool: "Edit", target: "a.txt" },
    { type: "tool_finished", call_id: "c", outcome: "failed" },
    { type: "usage_reported", input_tokens: 1200, output_tokens: 45, cost_microusd: 12346 },
    { type: "error_reported", message: "Rate limited" },
  ];
  const next = reduceSessionEvents(snapshot([approval]), activity.map((payload, index) =>
    event(`900719925474099${index + 3}`, payload)));
  expect(next.session).toMatchObject({ state: "running", outcome: "none" });
  expect(next.approvals).toEqual([approval]);
});

it("reads events that an older version recorded", () => {
  const current = snapshot();
  current.cursor.schema_version = 3;
  expect(reduceSessionEvents(current, [event("9007199254740993", idle)]).session.state).toBe("idle");
});

it("rejects another session, another version, and rows beyond the high-water mark", () => {
  const seq = "9007199254740993";
  expect(() => reduceSessionEvents(snapshot(), [event(seq, idle, { session_id: "other" })])).toThrow();
  expect(() => reduceSessionEvents(snapshot(), [event(seq, idle, { project_id: "other" })])).toThrow();
  expect(() => reduceSessionEvents(snapshot(), [event(seq, idle, { schema_version: 2 })])).toThrow();
  expect(() => reduceSessionEvents(snapshot(), [event("9007199254741000", idle)])).toThrow();
});
