import type { CodingSession, SessionProviderKind } from "../desktop";
import { isSettled } from "./sessionReplay";

const PROMPT_LIMIT = 8000;

export function sessionLabel(value: string) {
  return value.replaceAll("_", " ");
}

export function promptTooLong(prompt: string) {
  return Array.from(prompt).length > PROMPT_LIMIT;
}

export const promptLimitMessage = "Prompts can be at most 8,000 characters. Shorten this one to continue.";

export const cannotTell = "Devpulse can't tell whether this finished";

const names: Record<SessionProviderKind, string> = { fake: "Simulation", claude: "Claude" };

/** Always from a stored session, never from what the user is choosing. */
export function providerName(provider: SessionProviderKind) {
  return names[provider] ?? "Agent not known";
}

const dayAndClock = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });

/** Who runs a session and when it began, if that is known. */
export function sessionOrigin(provider: SessionProviderKind, startedAt: string | null | undefined) {
  const started = new Date(startedAt ?? "");
  return Number.isNaN(started.getTime()) ? providerName(provider) : `${providerName(provider)} · ${dayAndClock.format(started)}`;
}

export type SessionLook = { label: string; icon: "clock" | "check" | "close" | "alert"; tone?: "warn" | "bad" };

export function sessionLook({ state, outcome }: Pick<CodingSession, "state" | "outcome">): SessionLook {
  // Doubt is never shown as success, and never as something that the user did.
  if (outcome === "unknown" && isSettled(state)) return { label: cannotTell, icon: "alert", tone: "warn" };
  switch (state) {
    case "starting":
    case "running":
      return { label: "Working", icon: "clock" };
    case "awaiting_approval":
      return { label: "Needs approval", icon: "alert", tone: "warn" };
    case "idle":
      switch (outcome) {
        case "succeeded":
          return { label: "Finished", icon: "check" };
        case "denied":
          return { label: "Finished, denied", icon: "close" };
        case "refused":
          return { label: "Finished, some edits refused", icon: "close" };
        case "cancelled":
          return { label: "Stopped", icon: "close" };
        case "failed":
          return { label: "Failed", icon: "alert", tone: "bad" };
        default:
          return { label: cannotTell, icon: "alert", tone: "warn" };
      }
    case "interrupted":
      return { label: outcome === "cancelled" ? "Stopped" : "Interrupted", icon: "close" };
    case "failed":
      return { label: "Failed", icon: "alert", tone: "bad" };
    case "unknown":
      return { label: cannotTell, icon: "alert", tone: "warn" };
  }
}
