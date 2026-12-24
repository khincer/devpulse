import { useRef, useState, type RefObject } from "react";
import { desktop } from "../desktop";
import type { CodingSession } from "../desktop";
import { asError, errorCode } from "../desktopError";
import { useFocusReturn } from "./focusReturn";
import { useRetainedKeys } from "./retainedKeys";

/** Stops are tracked apart from other requests, so a start or resume that is still pending never blocks one. */
export function useSessionStops(projectId: string, fallback: RefObject<HTMLElement | null>) {
  const [stopping, setStopping] = useState<readonly string[]>([]);
  const [error, setError] = useState<Error | null>(null);
  const sent = useRef<{ runId: string; confirmed: Promise<boolean> }[]>([]);
  const returnFocusTo = useFocusReturn(stopping.length > 0, fallback);
  const keys = useRetainedKeys();

  async function stop(session: Pick<CodingSession, "id" | "run_id">, control: HTMLElement, refresh: () => Promise<unknown>) {
    const { id, run_id: runId } = session;
    const request = `stop/${runId}`;
    returnFocusTo(control);
    setError(null);
    setStopping((current) => [...current, runId]);
    const response = desktop.stopCodingSession(projectId, id, keys.keyFor(request));
    sent.current.push({ runId, confirmed: response.then(() => true, () => false) });
    try {
      await response;
      keys.succeeded(request);
    } catch (reason) {
      // Stopping twice is harmless, but a stop that Devpulse could not confirm is never sent again under its key.
      if (errorCode(reason)) keys.forget(request);
      setError(asError(reason, "The session could not be stopped."));
    }
    await refresh();
    setStopping((current) => current.filter((item) => item !== runId));
  }

  /** Forgets earlier stops, so they cannot explain why the start that follows failed. */
  function beginStart() {
    sent.current = [];
  }

  /** Whether the user stopped a run that did not exist yet when the current start began. */
  async function stoppedSince(known: ReadonlySet<string>) {
    const confirmed = sent.current.filter(({ runId }) => !known.has(runId)).map((item) => item.confirmed);
    return (await Promise.all(confirmed)).includes(true);
  }

  return { stop, beginStart, stoppedSince, error, isStopping: (session: Pick<CodingSession, "run_id">) => stopping.includes(session.run_id) };
}
