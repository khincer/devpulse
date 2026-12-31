import type { SessionApproval, SessionEvent, SessionPrompt } from "../desktop";
import { isSettled } from "./sessionReplay";
import { cannotTell, sessionLabel } from "./sessionText";

export type ToolCall = { label: string; state: "running" | "succeeded" | "failed" | "unfinished" };

export type ConversationItem = { id: string } & (
  | { kind: "prompt" | "reply"; text: string; at: string }
  | { kind: "tools"; calls: ToolCall[] }
  | { kind: "approval"; approval: SessionApproval }
  | { kind: "note"; text: string; tone?: "bad" }
);

function describeApproval({ action, resources }: SessionApproval) {
  return resources.length ? `${action} (${resources.join(", ")})` : action;
}

function describeUsage(usage: Extract<SessionEvent["payload"], { type: "usage_reported" }>) {
  const count = (tokens: number) => tokens.toLocaleString("en-US");
  const tokens = `${count(usage.input_tokens)} input and ${count(usage.output_tokens)} output tokens`;
  return usage.cost_microusd === null ? tokens
    : `${tokens}, estimated cost $${(usage.cost_microusd / 1_000_000).toFixed(4)}`;
}

/** Turns a session's events into what a reader follows. Routine progress is left out: the header shows it. */
export function buildConversation(
  events: SessionEvent[], prompts: SessionPrompt[], approvals: SessionApproval[],
): ConversationItem[] {
  const items: ConversationItem[] = [];
  const unplaced = new Map(prompts.map((prompt) => [prompt.operation_id, prompt]));
  const current = new Map(approvals.map((approval) => [approval.id, approval]));
  const asked = new Map<string, SessionApproval>();
  const answered = new Set<string>();
  for (const { payload } of events) {
    if (payload.type === "approval_resolved" || payload.type === "approval_withdrawn") answered.add(payload.approval_id);
  }
  // Call IDs are only unique within a run, and a call can end after other messages arrived.
  const open = new Map<string, { runId: string; call: ToolCall }>();
  const callKey = (event: SessionEvent, callId: string) => `${event.run_id}/${callId}`;

  for (const event of events) {
    const { id, payload } = event;
    const note = (text: string, tone?: "bad") => items.push({ id, kind: "note", text, tone });
    const prompt = event.operation_id ? unplaced.get(event.operation_id) : undefined;
    if (prompt) {
      unplaced.delete(prompt.operation_id);
      items.push({ id: `prompt/${prompt.operation_id}`, kind: "prompt", text: prompt.text, at: event.occurred_at });
    }
    switch (payload.type) {
      case "session_created":
        if (!prompt) note("Session started");
        break;
      case "state_changed":
        if (isSettled(payload.state)) {
          for (const [key, { runId, call }] of open) {
            if (runId !== event.run_id) continue;
            call.state = "unfinished";
            open.delete(key);
          }
        }
        if (payload.state === "starting") {
          if (!prompt) note("Session continued");
        } else if (payload.state === "unknown" || (isSettled(payload.state) && payload.outcome === "unknown")) {
          note(cannotTell, "bad");
        } else if (payload.state === "failed" || (payload.state === "idle" && payload.outcome === "failed")) {
          note("Run failed", "bad");
        } else if (payload.state === "interrupted") {
          note(payload.outcome === "cancelled" ? "Run stopped" : "Run interrupted");
        }
        break;
      case "output_added":
        items.push({ id, kind: "reply", text: payload.text, at: event.occurred_at });
        break;
      case "tool_started": {
        const call: ToolCall = { label: [payload.tool, payload.target].filter(Boolean).join(" "), state: "running" };
        open.set(callKey(event, payload.call_id), { runId: event.run_id, call });
        const last = items.at(-1);
        if (last?.kind === "tools") last.calls.push(call);
        else items.push({ id, kind: "tools", calls: [call] });
        break;
      }
      case "tool_finished": {
        const key = callKey(event, payload.call_id);
        const started = open.get(key);
        if (started) started.call.state = payload.outcome;
        open.delete(key);
        break;
      }
      case "approval_asked": {
        const approval = current.get(payload.approval.id) ?? payload.approval;
        asked.set(approval.id, approval);
        if (answered.has(approval.id)) break;
        if (approval.state === "pending") items.push({ id, kind: "approval", approval });
        else note(`Approval request closed without a decision: ${describeApproval(approval)}`);
        break;
      }
      case "approval_resolved":
      case "approval_withdrawn": {
        const approval = asked.get(payload.approval_id) ?? current.get(payload.approval_id);
        const subject = approval ? `: ${describeApproval(approval)}` : "";
        note((payload.type === "approval_resolved"
          ? payload.decision === "once" ? "You approved this once" : "You denied this"
          : payload.reason === "expired" ? "Approval request expired without a decision"
            : payload.reason === "target_changed" ? "Approval request withdrawn, the file changed"
              : payload.reason === "check_failed" ? "Approval request withdrawn, Devpulse couldn't confirm that Claude is still allowed"
                : "Approval request withdrawn, connection lost") + subject);
        break;
      }
      case "request_refused":
        // Written for the agent, which was told to do something else.
        note(`Devpulse refused a request without asking you. It told the agent: ${payload.reason}`);
        break;
      case "command_changed":
        if (payload.state === "failed") note("A request failed", "bad");
        else if (payload.state === "unknown") note("Devpulse could not confirm a request", "bad");
        else if (payload.state === "cancelled") note("A request was cancelled before it was sent");
        break;
      case "usage_reported":
        note(describeUsage(payload));
        break;
      case "error_reported":
        note(`Error: ${payload.message}`, "bad");
        break;
      case "retry_reported": {
        const text = "A request to the model failed. The agent is trying again.";
        const last = items.at(-1);
        if (last?.kind !== "note" || last.text !== text) note(text);
        break;
      }
      case "recovery_blocked":
        note(`Recovery blocked: ${sessionLabel(payload.code)}`, "bad");
        break;
    }
  }
  for (const approval of approvals) {
    if (approval.state === "pending" && !asked.has(approval.id)) {
      items.push({ id: `approval/${approval.id}`, kind: "approval", approval });
    }
  }
  return items;
}
