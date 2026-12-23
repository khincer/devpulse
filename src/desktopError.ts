import type { CodexError, CoreError, PlanningError, SessionError, StartupError } from "./bindings";

export type DesktopErrorCode = CoreError | StartupError | CodexError | PlanningError | SessionError;

/** A failure the backend reported, as opposed to a response that never arrived. */
export class DesktopRequestError extends Error {
  constructor(readonly code: DesktopErrorCode, message: string) {
    super(message);
    this.name = "DesktopRequestError";
  }
}

export function errorCode(error: unknown): string | undefined {
  if (!(error instanceof Error) || !("code" in error)) return undefined;
  return typeof error.code === "string" ? error.code : undefined;
}

export function asError(error: unknown, fallback: string): Error {
  return error instanceof Error ? error : new Error(fallback);
}
