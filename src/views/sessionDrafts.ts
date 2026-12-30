import { useEffect, useState } from "react";
import { desktop } from "../desktop";
import type { CodingSession, SessionDraft, SessionEvent } from "../desktop";
import { isSettled } from "./sessionReplay";

/** A longer message is stored in parts of this many characters. */
const STORED_PART = 8000;

/** What a draft says beyond the stored messages of its run, or null when it says nothing new. */
export function unstoredText({ run_id, text }: SessionDraft, events: SessionEvent[]): string | null {
  const parts = events.flatMap(({ run_id: run, payload }) =>
    run === run_id && payload.type === "output_added" ? [payload.text] : []);
  let message = "";
  for (const [index, part] of parts.entries()) {
    message += part;
    const continues = part.length >= STORED_PART && Array.from(part).length === STORED_PART;
    if (continues && index + 1 < parts.length) continue;
    if (message.startsWith(text)) return null;
    // Only its first parts have been read so far.
    if (continues && text.startsWith(message)) return text.slice(message.length);
    message = "";
  }
  return text;
}

/**
 * The text that the current run is still writing. It is never stored and stays out of the query cache.
 * The last message that was stored replaces it, and a run that ended has none.
 */
export function useSessionDraft(session: CodingSession, events: SessionEvent[]) {
  const { id, run_id } = session;
  const [drafts, setDrafts] = useState<SessionDraft[]>([]);
  useEffect(() => {
    let active = true;
    let stop: (() => void) | undefined;
    void desktop.onSessionDraft((draft) => {
      if (!active || draft.session_id !== id) return;
      // The text of a new run can arrive before the run itself is known here, and the text of an older run after it.
      setDrafts((current) => [...current.filter((item) => item.run_id !== draft.run_id).slice(-1), draft]);
    }).then((unlisten) => {
      if (active) stop = unlisten;
      else unlisten();
      // Without drafts, messages still appear once they are complete.
    }, () => undefined);
    return () => {
      active = false;
      stop?.();
    };
  }, [id]);
  const draft = drafts.find((item) => item.run_id === run_id);
  if (!draft?.text || isSettled(session.state) || session.state === "unknown") return null;
  return unstoredText(draft, events);
}
