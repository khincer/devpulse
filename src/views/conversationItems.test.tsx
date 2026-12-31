import { expect, it } from "vitest";
import type { SessionApproval, SessionEvent } from "../desktop";
import { buildConversation } from "./conversationItems";

let seq = 0;
type Fields = Partial<SessionEvent>;
const event = (payload: SessionEvent["payload"], fields: Fields = {}): SessionEvent => ({
  id: `e${++seq}`, project_id: "p", session_id: "s", run_id: "r", seq: String(seq), schema_version: 3,
  operation_id: null, causation_id: null, occurred_at: "2026-12-22T12:00:00Z", payload, ...fields,
});
const approval = (id: string, state: SessionApproval["state"] = "pending"): SessionApproval => ({
  id, project_id: "p", session_id: "s", run_id: "r", revision: 1, provider_request_id: id,
  action: "Edit a file", resources: ["a  b.txt"], state, detail: null,
});
const started = (call_id: string, tool: string, target = "") => event({ type: "tool_started", call_id, tool, target });
const finished = (call_id: string, outcome: "succeeded" | "failed") => event({ type: "tool_finished", call_id, outcome });
const ended = (state: "idle" | "interrupted" | "failed", outcome: "succeeded" | "cancelled" | "failed" | "none" | "refused") =>
  event({ type: "state_changed", state, outcome });
const build = (events: SessionEvent[], approvals: SessionApproval[] = [], prompts: [string, string][] = []) =>
  buildConversation(events, prompts.map(([operation_id, text]) => ({ operation_id, run_id: "r", text })), approvals);
const notes = (events: SessionEvent[]) => build(events).map((item) => item.kind === "note" ? item.text : item.kind);

it("places each prompt where its command began and keeps its text exactly", () => {
  const items = build([
    event({ type: "session_created" }, { operation_id: "o1" }),
    event({ type: "command_changed", operation_id: "o1", state: "prepared" }, { operation_id: "o1" }),
    event({ type: "output_added", text: "Hello\n  there" }),
    event({ type: "state_changed", state: "starting", outcome: "none" }, { operation_id: "o2" }),
  ], [], [["o1", "First"], ["o2", "  Second\nline"]]);
  expect(items).toMatchObject([
    { kind: "prompt", text: "First" }, { kind: "reply", text: "Hello\n  there" }, { kind: "prompt", text: "  Second\nline" },
  ]);
});

it("marks where a run began when its prompt was not saved", () => {
  expect(notes([event({ type: "session_created" }, { operation_id: "o" })])).toEqual(["Session started"]);
  expect(notes([event({ type: "state_changed", state: "starting", outcome: "none" }, { operation_id: "o" })]))
    .toEqual(["Session continued"]);
});

it("groups consecutive tool calls and records how each one ended", () => {
  const items = build([
    started("1", "Read", "a.txt"), finished("1", "succeeded"), started("2", "Test"),
    event({ type: "command_changed", operation_id: "o", state: "acknowledged" }), started("3", "Edit", "a.txt"),
    event({ type: "output_added", text: "Checking" }), finished("2", "failed"), started("4", "Read", "b.txt"),
  ]);
  expect(items).toMatchObject([
    { kind: "tools", calls: [
      { label: "Read a.txt", state: "succeeded" }, { label: "Test", state: "failed" }, { label: "Edit a.txt", state: "running" }] },
    { kind: "reply" },
    { kind: "tools", calls: [{ label: "Read b.txt", state: "running" }] },
  ]);
});

it("does not leave a tool call running after its run ended", () => {
  const items = build([started("1", "Read"), ended("interrupted", "cancelled")]);
  expect(items).toMatchObject([{ calls: [{ state: "unfinished" }] }, { kind: "note", text: "Run stopped" }]);
});

it("keeps calls with the same ID in different runs apart", () => {
  const items = build([
    started("1", "Read"), ended("idle", "succeeded"),
    event({ type: "tool_started", call_id: "1", tool: "Edit", target: "" }, { run_id: "r2" }),
    event({ type: "tool_finished", call_id: "1", outcome: "failed" }, { run_id: "r2" }),
  ]);
  expect(items).toMatchObject([{ calls: [{ label: "Read", state: "unfinished" }, { label: "Edit", state: "failed" }] }]);
});

it("offers a pending approval in place and replaces it with the decision", () => {
  const asked = event({ type: "approval_asked", approval: approval("a") });
  expect(build([asked], [approval("a")])).toMatchObject([{ kind: "approval", approval: { id: "a" } }]);
  const decide = (decision: "once" | "reject") => notes([asked, event({ type: "approval_resolved", approval_id: "a", decision })]);
  expect(decide("once")).toEqual(["You approved this once: Edit a file (a  b.txt)"]);
  expect(decide("reject")).toEqual(["You denied this: Edit a file (a  b.txt)"]);
});

it("explains why an unanswered approval is gone", () => {
  const asked = event({ type: "approval_asked", approval: approval("a") });
  const withdrawn = (reason: "expired" | "connection_lost" | "target_changed" | "check_failed") =>
    notes([asked, event({ type: "approval_withdrawn", approval_id: "a", reason })]);
  expect(withdrawn("expired")).toEqual(["Approval request expired without a decision: Edit a file (a  b.txt)"]);
  expect(withdrawn("connection_lost")).toEqual(["Approval request withdrawn, connection lost: Edit a file (a  b.txt)"]);
  expect(withdrawn("check_failed")).toEqual(["Approval request withdrawn, Devpulse couldn't confirm that Claude is still allowed: Edit a file (a  b.txt)"]);
  expect(withdrawn("target_changed")).toEqual(["Approval request withdrawn, the file changed: Edit a file (a  b.txt)"]);
  expect(build([asked, ended("interrupted", "cancelled")], [approval("a", "unavailable")]))
    .toMatchObject([{ text: "Approval request closed without a decision: Edit a file (a  b.txt)" }, { text: "Run stopped" }]);
});

it("shows a pending approval whose event has not loaded yet", () => {
  expect(build([], [approval("a"), approval("b", "resolved")])).toMatchObject([{ kind: "approval", approval: { id: "a" } }]);
});

it("turns usage, errors and recovery into notes and hides routine progress", () => {
  const usage = (cost_microusd: number | null) =>
    event({ type: "usage_reported", input_tokens: 1200, output_tokens: 45, cost_microusd });
  expect(notes([
    usage(12346), usage(null), event({ type: "error_reported", message: "Rate limited" }),
    event({ type: "recovery_blocked", code: "provider_unavailable" }),
    event({ type: "conversation_started" }),
    event({ type: "state_changed", state: "running", outcome: "none" }), ended("idle", "succeeded"),
  ])).toEqual([
    "1,200 input and 45 output tokens, estimated cost $0.0123", "1,200 input and 45 output tokens",
    "Error: Rate limited", "Recovery blocked: provider unavailable",
  ]);
});

it("says that Devpulse and not the user refused a request", () => {
  expect(notes([event({ type: "request_refused", reason: "This file does not exist." }), ended("idle", "refused")]))
    .toEqual(["Devpulse refused a request without asking you. It told the agent: This file does not exist."]);
});

it("shows once that the agent keeps trying to reach its model", () => {
  const retry = () => event({ type: "retry_reported" });
  const text = "A request to the model failed. The agent is trying again.";
  expect(notes([retry(), retry(), event({ type: "error_reported", message: "Rate limited" }), retry()]))
    .toEqual([text, "Error: Rate limited", text]);
});

it("never takes an unknown outcome for an interruption or a success", () => {
  const unknown = (state: "idle" | "interrupted" | "unknown") => event({ type: "state_changed", state, outcome: "unknown" });
  for (const state of ["idle", "interrupted", "unknown"] as const) {
    expect(notes([unknown(state)])).toEqual(["Devpulse can't tell whether this finished"]);
  }
});

it("reports runs and requests that did not end normally", () => {
  const command = (state: "failed" | "unknown" | "cancelled") => event({ type: "command_changed", operation_id: "o", state });
  expect(notes([
    ended("interrupted", "none"), ended("failed", "failed"), ended("idle", "failed"),
    event({ type: "state_changed", state: "unknown", outcome: "unknown" }),
    command("failed"), command("unknown"), command("cancelled"),
  ])).toEqual([
    "Run interrupted", "Run failed", "Run failed", "Devpulse can't tell whether this finished",
    "A request failed", "Devpulse could not confirm a request", "A request was cancelled before it was sent",
  ]);
});
