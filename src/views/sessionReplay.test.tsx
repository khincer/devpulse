import { expect, it } from "vitest";
import type { SessionApproval, SessionEvent, SessionSnapshot } from "../desktop";
import { reduceSessionEvents } from "./sessionReplay";
import { describeEvent } from "./sessionText";

const approval: SessionApproval = {
  id: "a", project_id: "p", session_id: "s", run_id: "r", revision: 1,
  provider_request_id: "request", action: "Inspect", resources: [], state: "pending",
};

function snapshot(approvals: SessionApproval[] = []): SessionSnapshot {
  return {
    session: {
      id: "s", project_id: "p", run_id: "r", provider: "fake", external_id: null, root: "D:/fixture",
      grant_generation: "g", revision: 4, state: "running", outcome: "none",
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
  expect(describeEvent(payload)).toBe("Approval request expired without a decision");
  expect(describeEvent({ ...payload, reason: "connection_lost" })).toBe("Approval request withdrawn: connection lost");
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

it("describes activity without changing the run's state or approvals", () => {
  const activity: [SessionEvent["payload"], string][] = [
    [{ type: "output_added", text: "Reading\nthe file" }, "Output: Reading\nthe file"],
    [{ type: "tool_started", call_id: "c", tool: "Edit", target: "a.txt" }, "Tool started: Edit (a.txt)"],
    [{ type: "tool_started", call_id: "c", tool: "Other", target: "" }, "Tool started: Other"],
    [{ type: "tool_finished", call_id: "c", outcome: "succeeded" }, "Tool finished"],
    [{ type: "tool_finished", call_id: "c", outcome: "failed" }, "Tool did not succeed"],
    [{ type: "usage_reported", input_tokens: 1200, output_tokens: 45, cost_microusd: 12346 },
      "Usage: 1,200 input and 45 output tokens · Estimated cost: $0.0123"],
    [{ type: "error_reported", message: "Rate limited" }, "Error: Rate limited"],
  ];
  expect(activity.map(([payload]) => describeEvent(payload))).toEqual(activity.map(([, text]) => text));
  expect(describeEvent({ type: "usage_reported", input_tokens: 1, output_tokens: 2, cost_microusd: null }))
    .toBe("Usage: 1 input and 2 output tokens");
  const next = reduceSessionEvents(snapshot([approval]), activity.map(([payload], index) =>
    event(`900719925474099${index + 3}`, payload)));
  expect(next.session).toMatchObject({ state: "running", outcome: "none" });
  expect(next.approvals).toEqual([approval]);
});

it("reads events that an older version recorded", () => {
  const current = snapshot();
  current.cursor.schema_version = 2;
  expect(reduceSessionEvents(current, [event("9007199254740993", idle)]).session.state).toBe("idle");
});

it("rejects another session, another version, and rows beyond the high-water mark", () => {
  const seq = "9007199254740993";
  expect(() => reduceSessionEvents(snapshot(), [event(seq, idle, { session_id: "other" })])).toThrow();
  expect(() => reduceSessionEvents(snapshot(), [event(seq, idle, { project_id: "other" })])).toThrow();
  expect(() => reduceSessionEvents(snapshot(), [event(seq, idle, { schema_version: 2 })])).toThrow();
  expect(() => reduceSessionEvents(snapshot(), [event("9007199254741000", idle)])).toThrow();
});
