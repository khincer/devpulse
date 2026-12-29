import type { CodingSession } from "../desktop";

const PROMPT_LIMIT = 8000;

export function sessionLabel(value: string) {
  return value.replaceAll("_", " ");
}

export function promptTooLong(prompt: string) {
  return Array.from(prompt).length > PROMPT_LIMIT;
}

export const promptLimitMessage = "Prompts can be at most 8,000 characters. Shorten this one to continue.";

export type SessionLook = { label: string; icon: "clock" | "check" | "close" | "alert"; tone?: "warn" | "bad" };

export function sessionLook({ state, outcome }: Pick<CodingSession, "state" | "outcome">): SessionLook {
  switch (state) {
    case "starting":
    case "running":
      return { label: "Working", icon: "clock" };
    case "awaiting_approval":
      return { label: "Needs approval", icon: "alert", tone: "warn" };
    case "idle":
      return outcome === "failed" ? { label: "Failed", icon: "alert", tone: "bad" }
        : outcome === "denied" ? { label: "Finished, denied", icon: "check" } : { label: "Finished", icon: "check" };
    case "interrupted":
      return { label: "Stopped", icon: "close" };
    case "failed":
      return { label: "Failed", icon: "alert", tone: "bad" };
    case "unknown":
      return { label: "State unknown", icon: "alert", tone: "warn" };
  }
}
