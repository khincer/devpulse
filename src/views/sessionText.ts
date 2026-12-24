import type { CodingSession, SessionEvent } from "../desktop";

const PROMPT_LIMIT = 8000;

export function sessionLabel(value: string) {
  return value.replaceAll("_", " ");
}

export function sessionStatus({ state, outcome }: Pick<CodingSession, "state" | "outcome">) {
  return `State: ${sessionLabel(state)} · Outcome: ${sessionLabel(outcome)}`;
}

export function promptTooLong(prompt: string) {
  return Array.from(prompt).length > PROMPT_LIMIT;
}

export const promptLimitMessage = "Prompts can be at most 8,000 characters. Shorten this one to continue.";

export function describeEvent(payload: SessionEvent["payload"]): string {
  switch (payload.type) {
    case "session_created":
      return "Session created";
    case "state_changed":
      return sessionStatus(payload);
    case "approval_asked": {
      const { action, resources } = payload.approval;
      return `Approval requested: ${action}${resources.length ? ` (${resources.join(", ")})` : ""}`;
    }
    case "approval_resolved":
      return payload.decision === "once" ? "Approval granted once" : "Approval denied";
    case "approval_withdrawn":
      return payload.reason === "expired"
        ? "Approval request expired without a decision" : "Approval request withdrawn: connection lost";
    case "command_changed":
      return `Command ${sessionLabel(payload.state)}`;
    case "output_added":
      return `Output: ${payload.text}`;
    case "tool_started":
      return `Tool started: ${payload.tool}${payload.target ? ` (${payload.target})` : ""}`;
    case "tool_finished":
      return payload.outcome === "succeeded" ? "Tool finished" : "Tool did not succeed";
    case "usage_reported": {
      const { input_tokens, output_tokens, cost_microusd } = payload;
      const count = (tokens: number) => tokens.toLocaleString("en-US");
      const usage = `Usage: ${count(input_tokens)} input and ${count(output_tokens)} output tokens`;
      return cost_microusd === null ? usage
        : `${usage} · Estimated cost: $${(cost_microusd / 1_000_000).toFixed(4)}`;
    }
    case "error_reported":
      return `Error: ${payload.message}`;
    case "recovery_blocked":
      return `Recovery blocked: ${sessionLabel(payload.code)}`;
  }
}
