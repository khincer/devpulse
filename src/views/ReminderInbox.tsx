import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import { ErrorNotice } from "../ui";
import { reminderChoices } from "./planningTime";
import "./Inbox.css";
export const inboxKey = ["reminder-inbox"] as const;
export function ReminderInbox({ onOpenTask }: {
  onOpenTask: (projectId: string, taskId: string) => void;
}) {
  const client = useQueryClient(), query = useQuery({ queryKey: inboxKey, queryFn: desktop.listReminderInbox });
  const [error, setError] = useState<Error | null>(null), [busy, setBusy] = useState(false), [snooze, setSnooze] = useState<string | null>(null), [local, setLocal] = useState(""), [offset, setOffset] = useState("");
  const choices = reminderChoices(local);
  async function act(action: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await action();
      setSnooze(null);
      await client.invalidateQueries({ queryKey: inboxKey });
      await client.invalidateQueries({ queryKey: ["project-plan"] });
    }
    catch (e) {
      setError(e instanceof Error ? e : new Error("Unable to update reminder."));
    }
    finally {
      setBusy(false);
    }
  }
  return <>
    <header className="page-heading">
      <div className="heading-text">
        <h1>Reminders</h1>
        <p>Saved on this device. Quit stops reminder processing; missed reminders appear on the next launch. Windows notifications are not enabled.</p>
      </div>
    </header>
    {query.error || error ? <div className="panel request-error">
      <ErrorNotice error={query.error ?? error} />
      {query.isError ? <button type="button" className="button secondary" onClick={() => void query.refetch()}>Retry reminders</button> : null}
    </div> : null}
    {query.isPending ? <p role="status" className="panel section-note">Loading reminders…</p> : null}
    {query.data ? <section className="panel" aria-label="Reminders to review">
      <p className="section-note">{!query.data.length ? "No reminders to review."
        : `${query.data.length} ${query.data.length === 1 ? "reminder" : "reminders"} to review, including missed reminders.`}</p>
      {query.data.length ? <ul className="inbox-list">{query.data.map(item => <li key={item.id}>
        <div className="inbox-item">
          <h2>{item.title}</h2>
          <p><time dateTime={item.scheduled_at}>{new Date(item.scheduled_at).toLocaleString()}</time></p>
        </div>
        <div className="row-actions">
          <button type="button" className="button secondary compact" onClick={() => onOpenTask(item.project_id, item.task_id)}>Open task</button>
          <button type="button" className="button secondary compact" disabled={busy || !item.actionable} onClick={() => void act(() => desktop.dismissReminder(item.id))}>Dismiss</button>
          <button type="button" className="button secondary compact" disabled={busy || !item.actionable} onClick={() => {
            setSnooze(item.id);
            setLocal("");
            setOffset("");
          }}>Snooze</button>
        </div>
        {snooze === item.id ? <form className="form-fields snooze-form" onSubmit={e => {
          e.preventDefault();
          const input = choices.find(c => String(c.offset_minutes) === (choices.length === 1 ? String(choices[0].offset_minutes) : offset));
          if (!input) {
            setError(new Error("Choose a valid local time and offset."));
            return;
          }
          void act(() => desktop.snoozeReminder(item.id, input));
        }}>
          <label>Snooze until<input required type="datetime-local" value={local} onChange={e => setLocal(e.target.value)} />
          </label>
          <label>UTC offset<select value={choices.length === 1 ? String(choices[0].offset_minutes) : offset} onChange={e => setOffset(e.target.value)}>
            <option value="">Choose offset</option>{choices.map(c => <option key={c.offset_minutes} value={c.offset_minutes}>{c.at}</option>)}</select>
          </label>
          <div className="form-actions">
            <button type="submit" className="button primary compact" disabled={busy}>Save snooze</button>
            <button type="button" className="button secondary compact" onClick={() => setSnooze(null)}>Cancel</button>
          </div>
        </form> : null}
      </li>)}</ul> : null}
    </section> : null}
  </>;
}
