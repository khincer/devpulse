import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import { ErrorNotice } from "../ui";
import { reminderChoices } from "./planningTime";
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
  return <section className="panel">
    <h1>Reminders</h1>
    <p>Saved on this device. Quit stops reminder processing; missed reminders appear on the next launch. Windows notifications are not enabled.</p>
    <ErrorNotice error={query.error ?? error} />
    {query.isPending ? <p role="status">Loading reminders…</p> : null}{query.isError ? <button onClick={() => void query.refetch()}>Retry reminders</button> : null}{query.data?.length === 0 ? <p>No reminders to review.</p> : null}{query.data?.length ? <p>{query.data.length} reminders to review, including missed reminders.</p> : null}
    <ul className="planning-list">{query.data?.map(item => <li key={item.id}>
      <div>
        <strong>{item.title}</strong>
        <p>{new Date(item.scheduled_at).toLocaleString()}</p>
        <button onClick={() => onOpenTask(item.project_id, item.task_id)}>Open task</button>
      </div>
      <button disabled={busy || !item.actionable} onClick={() => void act(() => desktop.dismissReminder(item.id))}>Dismiss</button>
      <button disabled={busy || !item.actionable} onClick={() => {
        setSnooze(item.id);
        setLocal("");
        setOffset("");
      }}>Snooze</button>{snooze === item.id ? <form onSubmit={e => {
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
        <button disabled={busy} type="submit">Save snooze</button>
        <button type="button" onClick={() => setSnooze(null)}>Cancel</button>
      </form> : null}</li>)}</ul>
  </section>;
}
