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
    case "recovery_blocked":
      return `Recovery blocked: ${sessionLabel(payload.code)}`;
  }
}
