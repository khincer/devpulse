import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from "react";
import type { ProjectMilestone, ProjectTask, TaskInput, TaskStatus } from "../desktop";
import { ActionMenu, MoreIcon } from "./ActionMenu";
import { CalendarDate } from "./DueDate";
import { useFocusReturn } from "./focusReturn";
import { localReminder, reminderChoices } from "./planningTime";
import { StatusMenu } from "./StatusMenu";
import { TaskSessions } from "./TaskSessions";
import { statusLabel, taskStatuses } from "./taskStatus";

const emptyTask: TaskInput = { title: "", details: "", status: "todo", due_date: null, milestone_id: null, reminder: null };

type Draft = {
  /** The saved task the draft started from, so a newer revision is reported as a conflict. */
  original: ProjectTask | null;
  input: TaskInput;
  local: string;
  offset: string;
};
function draftOf(task: ProjectTask | null): Draft {
  const reminder = task?.input.reminder;
  return {
    original: task,
    input: task?.input ?? { ...emptyTask },
    local: reminder ? localReminder(reminder.at) : "",
    offset: reminder ? String(reminder.offset_minutes) : "",
  };
}
const contents = ({ input, local, offset }: Draft) => JSON.stringify([input, local, offset]);

export function TaskPanel({ projectId, task, startEditing, milestones, busy, feedback, onSave, onStatus, onDelete, onInvalid, onClose, onOpenSession }: {
  projectId: string;
  /** Null for a task that has not been created yet. */
  task: ProjectTask | null;
  /** Opens straight into the form. Saving or cancelling then closes the panel. */
  startEditing: boolean;
  milestones: ProjectMilestone[];
  busy: boolean;
  feedback: ReactNode;
  onSave: (original: ProjectTask | null, input: TaskInput) => Promise<boolean>;
  onStatus: (task: ProjectTask, status: TaskStatus) => void;
  onDelete: (task: ProjectTask) => void;
  onInvalid: (error: Error) => void;
  onClose: () => void;
  onOpenSession?: (sessionId: string) => void;
}) {
  const headingId = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const titleInput = useRef<HTMLInputElement>(null);
  const lastFocus = useRef<HTMLElement>(null);
  const editButton = useRef<HTMLButtonElement>(null);
  const [draft, setDraft] = useState<Draft | null>(() => startEditing ? draftOf(task) : null);
  const [prompting, setPrompting] = useState(false);
  const focusNext = useRef<"title" | "heading" | "edit" | null>(startEditing ? "title" : "heading");
  const returnFocusTo = useFocusReturn(busy, heading);

  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal();
  }, []);
  useEffect(() => {
    if (busy || !focusNext.current) return;
    ({ title: titleInput, heading, edit: editButton })[focusNext.current].current?.focus();
    focusNext.current = null;
  }, [busy, draft]);

  const dirty = prompting || (draft !== null && contents(draft) !== contents(draftOf(draft.original)));
  function mayDismiss() {
    return !busy && (!dirty || window.confirm("Discard unsaved changes?"));
  }
  function finishEditing() {
    if (startEditing) return onClose();
    focusNext.current = "edit";
    setDraft(null);
  }
  const choices = reminderChoices(draft?.local ?? "");
  const offset = choices.length === 1 ? String(choices[0].offset_minutes) : draft?.offset;

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!draft) return;
    const reminder = draft.local ? choices.find((item) => String(item.offset_minutes) === offset) : null;
    if (draft.local && !reminder) {
      onInvalid(new Error("Choose a valid reminder time and UTC offset."));
      return;
    }
    returnFocusTo((event.nativeEvent as SubmitEvent).submitter);
    if (await onSave(draft.original, { ...draft.input, reminder: reminder ?? null })) finishEditing();
  }
  function update(input: Partial<TaskInput>) {
    setDraft((current) => current && { ...current, input: { ...current.input, ...input } });
  }

  return (
    <dialog ref={dialog} className="task-panel" aria-labelledby={headingId} closedby="any"
      onCancel={(event) => {
        // The browser closes the dialog after an uncancelable cancel, so onClose asks instead.
        if (event.target !== event.currentTarget || !event.cancelable) return;
        event.preventDefault();
        if (mayDismiss()) onClose();
      }}
      onFocus={(event) => { lastFocus.current = event.target; }}
      onClose={(event) => {
        if (event.target !== event.currentTarget) return;
        if (mayDismiss()) return onClose();
        const focused = lastFocus.current;
        event.currentTarget.showModal();
        focused?.focus();
      }}>
      <header>
        <h2 id={headingId} ref={heading} tabIndex={-1}>{task?.input.title ?? "New task"}</h2>
        <button type="button" className="icon-button" aria-label="Close details" disabled={busy}
          onClick={() => { if (mayDismiss()) onClose(); }}>
          <svg aria-hidden="true" viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round"><path d="m3.5 3.5 9 9m0-9-9 9" /></svg>
        </button>
      </header>
      {feedback}
      {draft ? (
        <form className="form-fields" onSubmit={(event) => void submit(event)}>
          <fieldset disabled={busy}>
            <legend className={draft.original ? undefined : "visually-hidden"}>{draft.original ? "Edit task" : "New task"}</legend>
            <label>Task title
              <input ref={titleInput} required value={draft.input.title} onChange={(event) => update({ title: event.target.value })} />
            </label>
            <label>Details
              <textarea rows={5} value={draft.input.details} onChange={(event) => update({ details: event.target.value })} />
            </label>
            <label>Task status
              <select value={draft.input.status} onChange={(event) => update({ status: event.target.value as TaskStatus })}>
                {taskStatuses.map((status) => <option key={status} value={status}>{statusLabel[status]}</option>)}
              </select>
            </label>
            <label>Due date
              <input type="date" value={draft.input.due_date ?? ""} onChange={(event) => update({ due_date: event.target.value || null })} />
            </label>
            <label>Milestone
              <select value={draft.input.milestone_id ?? ""} onChange={(event) => update({ milestone_id: event.target.value || null })}>
                <option value="">No milestone</option>
                {milestones.map((item) => <option key={item.id} value={item.id}>{item.input.title}</option>)}
              </select>
            </label>
            <label>Reminder time
              <input type="datetime-local" value={draft.local}
                onChange={(event) => setDraft({ ...draft, local: event.target.value, offset: "" })} />
            </label>
            {draft.local ? (
              <label>Reminder UTC offset
                <select value={offset} onChange={(event) => setDraft({ ...draft, offset: event.target.value })}>
                  <option value="">Choose offset</option>
                  {choices.map((item) => <option value={item.offset_minutes} key={item.offset_minutes}>{item.at} ({item.zone})</option>)}
                </select>
              </label>
            ) : null}
            <p>Due dates do not create reminders. Clear the reminder time to cancel it. Marking a task done also clears its reminder.</p>
            <div className="form-actions">
              <button className="button primary" type="submit">{busy ? "Saving…" : "Save task"}</button>
              <button className="button secondary" type="button" onClick={finishEditing}>Cancel</button>
            </div>
          </fieldset>
        </form>
      ) : task ? (
        <>
          <dl className="task-facts">
            <div><dt>Status</dt><dd>
              <StatusMenu task={task} disabled={busy} onChange={(status, trigger) => {
                returnFocusTo(trigger);
                onStatus(task, status);
              }} />
            </dd></div>
            <div><dt>Due date</dt><dd>{task.input.due_date ? <CalendarDate value={task.input.due_date} withYear /> : "None"}</dd></div>
            <div><dt>Milestone</dt><dd>{milestones.find((item) => item.id === task.input.milestone_id)?.input.title ?? "None"}</dd></div>
            <div><dt>Reminder</dt><dd>
              {task.input.reminder ? `${new Date(task.input.reminder.at).toLocaleString()} (${task.input.reminder.zone})` : "None"}
            </dd></div>
          </dl>
          <section>
            <h3>Description</h3>
            <p className={task.input.details ? "task-details" : "plan-muted"}>{task.input.details || "No description."}</p>
            <div className="task-panel-actions">
            <button type="button" className="button secondary compact" ref={editButton} disabled={busy} onClick={() => {
              focusNext.current = "title";
              setDraft(draftOf(task));
            }}>Edit task</button>
            <ActionMenu className="icon-button" label="More actions" disabled={busy} items={[{
              label: "Delete task", danger: true, onSelect: (trigger) => {
                returnFocusTo(trigger);
                onDelete(task);
              },
            }]}><MoreIcon /></ActionMenu>
            </div>
          </section>
        </>
      ) : null}
      {task ? (
        <TaskSessions projectId={projectId} taskId={task.id} onOpenSession={onOpenSession} onDraftChange={setPrompting} />
      ) : null}
    </dialog>
  );
}
