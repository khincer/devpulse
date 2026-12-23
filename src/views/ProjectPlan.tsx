import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { TaskInput, ProjectTask, MilestoneInput, ProjectMilestone } from "../desktop";
import { ErrorNotice } from "../ui";
import { localReminder, reminderChoices } from "./planningTime";
import { TaskSessions } from "./TaskSessions";
import "./ProjectPlan.css";
export const planKey = (id: string) => ["project-plan", id] as const;
const emptyTask: TaskInput = { title: "", details: "", status: "todo", due_date: null, milestone_id: null, reminder: null };
const emptyMilestone: MilestoneInput = { title: "", target_date: null, state: "planned", position: 0 };
type ProjectPlanProps = {
  projectId: string;
  selectedTaskId?: string;
  /** Opens the new-task form on arrival. Later changes are ignored. */
  startWithNewTask?: boolean;
  onOpenSession?: (sessionId: string) => void;
};
export function ProjectPlan(props: ProjectPlanProps) {
  return <PlanEditor key={props.projectId} {...props} />;
}
function PlanEditor({ projectId, selectedTaskId, startWithNewTask, onOpenSession }: ProjectPlanProps) {
  const client = useQueryClient();
  const returnFocus = useRef<HTMLButtonElement | null>(null);
  const focusedTask = useRef<string | undefined>(undefined);
  const query = useQuery({ queryKey: planKey(projectId), queryFn: () => desktop.getProjectPlan(projectId) });
  const [tab, setTab] = useState("tasks"), [filter, setFilter] = useState("all");
  const [task, setTask] = useState<TaskInput | null>(() => startWithNewTask ? { ...emptyTask } : null), [original, setOriginal] = useState<ProjectTask | null>(null);
  const [milestone, setMilestone] = useState<MilestoneInput | null>(null), [originalMilestone, setOriginalMilestone] = useState<ProjectMilestone | null>(null);
  const [local, setLocal] = useState(""), [choice, setChoice] = useState("");
  const [error, setError] = useState<Error | null>(null), [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!task && !milestone && !busy)
      returnFocus.current?.focus();
  }, [task, milestone, busy]);
  async function run(action: () => Promise<unknown>, close?: () => void) {
    setBusy(true);
    setError(null);
    try {
      await action();
      close?.();
      await client.invalidateQueries({ queryKey: planKey(projectId) });
      await client.invalidateQueries({ queryKey: ["reminder-inbox"] });
    }
    catch (e) {
      setError(e instanceof Error ? e : new Error("Unable to save."));
    }
    finally {
      setBusy(false);
    }
  }
  const tasks = query.data?.tasks ?? [], milestones = query.data?.milestones ?? [];
  useEffect(() => {
    if (!selectedTaskId || focusedTask.current === selectedTaskId || !query.data || task || milestone)
      return;
    const row = document.getElementById(`task-${selectedTaskId}`);
    if (!row)
      return;
    focusedTask.current = selectedTaskId;
    row.scrollIntoView?.({ block: "nearest" });
    row.querySelector<HTMLButtonElement>("button")?.focus();
  }, [selectedTaskId, query.data, task, milestone]);
  const choices = reminderChoices(local);
  function edit(t: ProjectTask | null) {
    setOriginal(t);
    setTask(t?.input ?? { ...emptyTask });
    setLocal(t?.input.reminder ? localReminder(t.input.reminder.at) : "");
    setChoice(t?.input.reminder ? String(t.input.reminder.offset_minutes) : "");
    setError(null);
  }
  return <section className="panel project-plan">
    <header className="panel-heading">
      <div>
        <h1>Plan</h1>
        <p>Tasks and milestones saved on this device.</p>
      </div>
    </header>
    <nav aria-label="Plan sections">
      <button className="button secondary" aria-pressed={tab === "tasks"} onClick={() => setTab("tasks")}>Tasks</button> <button className="button secondary" aria-pressed={tab === "roadmap"} onClick={() => setTab("roadmap")}>Roadmap</button>
    </nav>
    {query.isPending ? <p role="status">Loading plan…</p> : null}
    <ErrorNotice error={query.error ?? error} />
    {query.isError || error ? <button onClick={async () => {
      await query.refetch();
      setTask(null);
      setMilestone(null);
      setError(null);
    }}>Reload plan and discard draft</button> : null}
    {query.data && (tab === "tasks" ? <>
      <div className="planning-toolbar">
        <button className="button primary" disabled={busy} ref={button => {
          // The form can open without a click, so closing it still needs somewhere to return focus.
          if (startWithNewTask && button) returnFocus.current ??= button;
        }} onClick={event => {
          returnFocus.current = event.currentTarget;
          edit(null);
        }}>Add task</button>
        <label>Status filter<select value={filter} onChange={e => setFilter(e.target.value)}>{["all", "todo", "in_progress", "blocked", "done"].map(s => <option key={s} value={s}>{s.replaceAll("_", " ")}</option>)}</select>
        </label>
      </div>
      {task && <form className="planning-form" onSubmit={e => {
        e.preventDefault();
        const reminder = local ? choices.find(c => String(c.offset_minutes) === (choices.length === 1 ? String(choices[0].offset_minutes) : choice)) : null;
        if (local && !reminder) {
          setError(new Error("Choose a valid reminder time and UTC offset."));
          return;
        }
        void run(async () => {
          const saved = await desktop.saveProjectTask(projectId, original?.id ?? null, original?.revision ?? null, { ...task, reminder: reminder ?? null });
          client.setQueryData(planKey(projectId), { tasks: [...tasks.filter(t => t.id !== saved.id), saved], milestones });
        }, () => setTask(null));
      }}>
        <fieldset disabled={busy}>
          <legend>{original ? "Edit task" : "New task"}</legend>
          <label>Task title<input autoFocus required value={task.title} onChange={e => setTask({ ...task, title: e.target.value })} />
          </label>
          <label>Details<textarea value={task.details} onChange={e => setTask({ ...task, details: e.target.value })} />
          </label>
          <label>Task status<select value={task.status} onChange={e => setTask({ ...task, status: e.target.value as TaskInput["status"] })}>{["todo", "in_progress", "blocked", "done"].map(s => <option key={s}>{s}</option>)}</select>
          </label>
          <label>Due date<input type="date" value={task.due_date ?? ""} onChange={e => setTask({ ...task, due_date: e.target.value || null })} />
          </label>
          <label>Milestone<select value={task.milestone_id ?? ""} onChange={e => setTask({ ...task, milestone_id: e.target.value || null })}>
            <option value="">No milestone</option>{milestones.map(m => <option key={m.id} value={m.id}>{m.input.title}</option>)}</select>
          </label>
          <label>Reminder time<input type="datetime-local" value={local} onChange={e => {
            setLocal(e.target.value);
            setChoice("");
          }} />
          </label>{local && <label>Reminder UTC offset<select value={choices.length === 1 ? String(choices[0].offset_minutes) : choice} onChange={e => setChoice(e.target.value)}>
            <option value="">Choose offset</option>{choices.map(c => <option value={c.offset_minutes} key={c.offset_minutes}>{c.at} ({c.zone})</option>)}</select>
          </label>}
          <p>Due dates do not create reminders. Clear the reminder time to cancel it.</p>
          <button className="button primary" type="submit">{busy ? "Saving…" : "Save task"}</button> <button type="button" onClick={() => setTask(null)}>Cancel</button>
        </fieldset>
      </form>}
      {!tasks.length ? <p>No tasks yet.</p> : <ul className="planning-list">{tasks.filter(t => filter === "all" || t.input.status === filter).map(t => <li key={t.id} id={`task-${t.id}`} data-selected={selectedTaskId === t.id}>
        <div>
          <strong>{t.input.title}</strong>
          <p>{t.input.status.replaceAll("_", " ")}{t.input.due_date ? ` · Due ${t.input.due_date}` : ""}</p>
          <p>{t.input.details}</p>{t.input.reminder ? <p>Reminder: {new Date(t.input.reminder.at).toLocaleString()} ({t.input.reminder.zone})</p> : null}</div>
        <button disabled={busy} onClick={event => {
          returnFocus.current = event.currentTarget;
          edit(t);
        }}>Edit {t.input.title}</button>
        <button disabled={busy} onClick={() => {
          if (window.confirm(`Delete task “${t.input.title}”?`))
            void run(() => desktop.deleteProjectTask(projectId, t.id, t.revision));
        }}>Delete task</button>
        <TaskSessions projectId={projectId} taskId={t.id} onOpenSession={onOpenSession} />
      </li>)}</ul>}</> : <>
      <button className="button primary" disabled={busy} onClick={event => {
        returnFocus.current = event.currentTarget;
        setOriginalMilestone(null);
        setMilestone({ ...emptyMilestone, position: milestones.length });
      }}>Add milestone</button>
      {milestone && <form className="planning-form" onSubmit={e => {
        e.preventDefault();
        void run(() => desktop.saveProjectMilestone(projectId, originalMilestone?.id ?? null, originalMilestone?.revision ?? null, milestone), () => setMilestone(null));
      }}>
        <fieldset disabled={busy}>
          <legend>Milestone</legend>
          <label>Milestone title<input autoFocus required value={milestone.title} onChange={e => setMilestone({ ...milestone, title: e.target.value })} />
          </label>
          <label>Target date<input type="date" value={milestone.target_date ?? ""} onChange={e => setMilestone({ ...milestone, target_date: e.target.value || null })} />
          </label>
          <label>Milestone state<select value={milestone.state} onChange={e => setMilestone({ ...milestone, state: e.target.value as MilestoneInput["state"] })}>{["planned", "in_progress", "done"].map(s => <option key={s}>{s}</option>)}</select>
          </label>
          <label>Position<input type="number" min="0" value={milestone.position} onChange={e => setMilestone({ ...milestone, position: Number(e.target.value) })} />
          </label>
          <button type="submit">Save milestone</button> <button type="button" onClick={() => setMilestone(null)}>Cancel</button>
        </fieldset>
      </form>}
      {!milestones.length ? <p>No milestones yet.</p> : <ol className="planning-list">{[...milestones].sort((a, b) => a.input.position - b.input.position || a.id.localeCompare(b.id)).map(m => {
        const linked = tasks.filter(t => t.input.milestone_id === m.id);
        return <li key={m.id}>
          <div>
            <strong>{m.input.title}</strong>
            <p>{m.input.state} · {linked.filter(t => t.input.status === "done").length}/{linked.length} tasks done {m.input.target_date ? `· Target ${m.input.target_date}` : ""}</p>
            <ul>{linked.map(t => <li key={t.id}>{t.input.title}</li>)}</ul>
          </div>
          <button disabled={busy} onClick={event => {
            returnFocus.current = event.currentTarget;
            setOriginalMilestone(m);
            setMilestone(m.input);
          }}>Edit {m.input.title}</button>
          <button disabled={busy} onClick={() => {
            if (window.confirm("Delete milestone? Linked tasks will be kept."))
              void run(() => desktop.deleteProjectMilestone(projectId, m.id, m.revision));
          }}>Delete milestone</button>
        </li>;
      })}</ol>}</>)}
  </section>;
}
