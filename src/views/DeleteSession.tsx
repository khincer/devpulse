import { useEffect, useId, useRef, useState } from "react";
import { desktop } from "../desktop";
import type { CodingSession } from "../desktop";
import { asError, errorCode } from "../desktopError";
import { ErrorNotice } from "../ui";
import { ActionMenu, MoreIcon } from "./ActionMenu";
import { useFocusReturn } from "./focusReturn";

type Deletion = { session: CodingSession; title: string; onDeleted: () => void };

function Confirmation({ session, title, onDeleted, onCancel }: Deletion & { onCancel: () => void }) {
  const id = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<Error | null>(null);
  const returnFocusTo = useFocusReturn(busy, cancel);

  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal();
    cancel.current?.focus();
  }, []);

  async function confirm(control: HTMLElement) {
    returnFocusTo(control);
    setBusy(true);
    setError(null);
    try {
      await desktop.deleteCodingSession(session.project_id, session.id);
      onDeleted();
    } catch (reason) {
      // An earlier try worked and only its answer was lost, or the session expired meanwhile.
      if (errorCode(reason) === "not_found") return onDeleted();
      setError(errorCode(reason) === "conflict"
        ? new Error("This session is active again. Stop it before you delete it.")
        : asError(reason, "The session could not be deleted."));
      setBusy(false);
    }
  }

  return (
    <dialog ref={dialog} className="confirm-dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-text`}
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) onCancel();
      }}
      onClose={(event) => {
        // The browser closes it on a second Escape, whatever the first one was told.
        if (busy) event.currentTarget.showModal();
        else onCancel();
      }}>
      <h2 id={`${id}-title`}>Delete this session?</h2>
      <div id={`${id}-text`}>
        <p className="confirm-subject">{title}</p>
        <p>This removes the conversation from Devpulse. You can't undo it.</p>
        {session.provider === "claude" ? (
          <p>Claude Code keeps its own copy on this computer. Edits you approved stay in your project.</p>
        ) : null}
      </div>
      <ErrorNotice error={error} />
      <div className="row-actions">
        <button type="button" className="button secondary" ref={cancel} disabled={busy} onClick={onCancel}>Cancel</button>
        <button type="button" className="button danger" disabled={busy}
          onClick={(event) => void confirm(event.currentTarget)}>{busy ? "Deleting…" : "Delete session"}</button>
      </div>
    </dialog>
  );
}

/**
 * Offered only for a session that has ended. Devpulse refuses to delete any other, and says so in the question if the
 * session became active while it was open.
 */
export function DeleteSession({ offered, disabled, ...deletion }: Deletion & { offered: boolean; disabled: boolean }) {
  const [asking, setAsking] = useState(false);
  const area = useRef<HTMLDivElement>(null);
  const returnFocusTo = useFocusReturn(asking, area);
  return (
    <div ref={area}>
      {offered ? <ActionMenu label="Session actions" className="icon-button" disabled={disabled} items={[{
        label: "Delete session", danger: true, onSelect: (trigger) => {
          returnFocusTo(trigger);
          setAsking(true);
        },
      }]}><MoreIcon /></ActionMenu> : null}
      {asking ? <Confirmation {...deletion} onCancel={() => setAsking(false)} /> : null}
    </div>
  );
}
