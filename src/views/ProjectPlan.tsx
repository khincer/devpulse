import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { TaskInput, TaskStatus, ProjectPlan as Plan, ProjectTask, MilestoneInput, ProjectMilestone } from "../desktop";
import { ErrorNotice, Icon } from "../ui";
import { ActionMenu, MoreIcon } from "./ActionMenu";
import { CalendarDate, DueDate } from "./DueDate";
import { StatusMenu } from "./StatusMenu";
import { TaskPanel } from "./TaskPanel";
import { milestoneLabel, milestoneStates, statusLabel, taskStatuses } from "./taskStatus";
import "./ProjectPlan.css";
export const planKey = (id: string) => ["project-plan", id] as const;
const emptyMilestone: MilestoneInput = { title: "", target_date: null, state: "planned", position: 0 };
const filters = ["all", ...taskStatuses] as const;
type Filter = typeof filters[number];
type Panel = {
  /** Null while creating a task. Otherwise the last known copy, used if the task disappears. */
  task: ProjectTask | null;
  editing: boolean;
  /** Changes to discard the panel's draft. */
  version: number;
};
type FocusTarget = () => HTMLElement | null | undefined;
const taskButton = (id: string): FocusTarget => () => document.getElementById(`task-open-${id}`);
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
  const query = useQuery({ queryKey: planKey(projectId), queryFn: () => desktop.getProjectPlan(projectId) });
  const [tab, setTab] = useState<"tasks" | "roadmap">("tasks"), [filter, setFilter] = useState<Filter>("all");
  const [panel, setPanel] = useState<Panel | null>(() => startWithNewTask ? { task: null, editing: true, version: 0 } : null);
  const [milestone, setMilestone] = useState<MilestoneInput | null>(null), [originalMilestone, setOriginalMilestone] = useState<ProjectMilestone | null>(null);
  const [message, setMessage] = useState("");
  const [error, setError] = useState<Error | null>(null), [busy, setBusy] = useState(false);
  const sections = useRef<HTMLElement>(null), addTask = useRef<HTMLButtonElement>(null), filterGroup = useRef<HTMLDivElement>(null);
  const openedTask = useRef<string | undefined>(undefined);
  const opener = useRef<HTMLElement | null>(null);
  const focusNext = useRef<FocusTarget[] | null>(null);
  const activeFilter: FocusTarget = () => filterGroup.current?.querySelector<HTMLElement>("[aria-pressed=true]");

  useEffect(() => {
    if (busy || panel || milestone || !focusNext.current) return;
    const targets = [...focusNext.current, () => addTask.current,
      () => sections.current?.querySelector<HTMLElement>("[aria-pressed=true]")];
    focusNext.current = null;
    for (const target of targets) {
      const control = target();
      if (control?.isConnected && !control.matches(":disabled")) {
        control.focus();
        return;
      }
    }
  }, [busy, panel, milestone, filter]);

  async function run(action: () => Promise<unknown>, done?: () => void) {
    setBusy(true);
    setError(null);
    setMessage("");
    try {
      await action();
      done?.();
      await client.invalidateQueries({ queryKey: planKey(projectId) });
      await client.invalidateQueries({ queryKey: ["reminder-inbox"] });
      return true;
    }
    catch (e) {
      setError(e instanceof Error ? e : new Error("Unable to save."));
      return false;
    }
    finally {
      setBusy(false);
    }
  }
  const tasks = query.data?.tasks ?? [], milestones = query.data?.milestones ?? [];
  const visible = tasks.filter(t => filter === "all" || t.input.status === filter);
  const count = (value: Filter) => value === "all" ? tasks.length : tasks.filter(t => t.input.status === value).length;

  function openPanel(task: ProjectTask | null, editing: boolean, from: HTMLElement | null) {
    opener.current = from;
    setError(null);
    setMessage("");
    setPanel({ task, editing, version: 0 });
  }
  function closePanel() {
    const id = panel?.task?.id;
    focusNext.current = [() => opener.current, ...id ? [taskButton(id), activeFilter] : []];
    setError(null);
    setPanel(null);
  }
  function closeMilestone() {
    focusNext.current = [() => opener.current];
    setMilestone(null);
  }
  useEffect(() => {
    if (!selectedTaskId || openedTask.current === selectedTaskId || !query.data || panel || milestone) return;
    const task = query.data.tasks.find(t => t.id === selectedTaskId);
    if (!task) return;
    openedTask.current = selectedTaskId;
    document.getElementById(`task-${selectedTaskId}`)?.scrollIntoView?.({ block: "nearest" });
    openPanel(task, false, null);
  }, [selectedTaskId, query.data, panel, milestone]);

  function store(saved: ProjectTask) {
    client.setQueryData<Plan>(planKey(projectId), plan => plan && {
      ...plan,
      tasks: plan.tasks.some(t => t.id === saved.id) ? plan.tasks.map(t => t.id === saved.id ? saved : t) : [...plan.tasks, saved],
    });
  }
  /** The row that takes the place of a task leaving the list. */
  function neighbour(id: string): FocusTarget[] {
    const index = visible.findIndex(t => t.id === id);
    const next = visible[index + 1] ?? visible[index - 1];
    return next ? [taskButton(next.id)] : [activeFilter];
  }
  async function changeStatus(task: ProjectTask, status: TaskStatus, trigger?: HTMLElement) {
    const leaves = filter !== "all" && filter !== status;
    const after = leaves ? neighbour(task.id) : [];
    let cleared = false;
    // Saving disables the trigger, which drops its focus even when the save fails.
    if (trigger) focusNext.current = [() => trigger];
    const saved = await run(async () => {
      const result = await desktop.saveProjectTask(projectId, task.id, task.revision, { ...task.input, status });
      cleared = Boolean(task.input.reminder && !result.input.reminder);
      if (trigger && leaves) focusNext.current = after;
      store(result);
    });
    if (saved) setMessage(`“${task.input.title}” is now ${statusLabel[status]}.${cleared ? " Its reminder was cleared." : ""}`);
  }
  function deleteTask(task: ProjectTask, trigger?: HTMLElement) {
    if (!window.confirm(`Delete task “${task.input.title}”?`)) return;
    const after = neighbour(task.id);
    if (trigger) focusNext.current = [() => trigger];
    void run(() => desktop.deleteProjectTask(projectId, task.id, task.revision), () => {
      focusNext.current = tab === "tasks" ? after : [];
      setPanel(null);
    }).then(deleted => { if (deleted) setMessage(`“${task.input.title}” was deleted.`); });
  }
  async function reload() {
    const { data } = await query.refetch();
    setError(null);
    setMilestone(null);
    if (!panel) {
      focusNext.current = [];
      return;
    }
    const current = data?.tasks.find(t => t.id === panel.task?.id);
    if (current) setPanel({ task: current, editing: false, version: panel.version + 1 });
    else closePanel();
  }

  const problem = query.error || error ? <div className="request-error">
    <ErrorNotice error={query.error ?? error} />
    <button type="button" className="button secondary" disabled={busy} onClick={() => void reload()}>
      {panel || milestone ? "Reload plan and discard draft" : "Reload plan"}</button>
  </div> : null;
  const status = <p role="status" className="plan-message">{message}</p>;
  const panelTask = panel?.task ? tasks.find(t => t.id === panel.task?.id) ?? panel.task : null;

  return <>
    <header className="page-heading">
      <div className="heading-text">
        <h1>Plan</h1>
        <p>Tasks and milestones saved on this device.</p>
      </div>
      {!query.data ? null : tab === "tasks" ? <button type="button" className="button primary" disabled={busy} ref={addTask}
        onClick={event => openPanel(null, true, event.currentTarget)}><Icon name="add" />Add task</button>
        : <button type="button" className="button primary" disabled={busy} onClick={event => {
          opener.current = event.currentTarget;
          setOriginalMilestone(null);
          setMilestone({ ...emptyMilestone, position: milestones.length });
        }}><Icon name="add" />Add milestone</button>}
    </header>
    <div className="plan-bar">
      <nav className="choice-group" aria-label="Plan sections" ref={sections}>
        <button type="button" aria-pressed={tab === "tasks"} onClick={() => setTab("tasks")}>Tasks</button>
        <button type="button" aria-pressed={tab === "roadmap"} onClick={() => setTab("roadmap")}>Roadmap</button>
      </nav>
      {panel ? null : status}
    </div>
    {problem && !panel ? <div className="panel">{problem}</div> : null}
    {query.isPending ? <p role="status" className="panel section-note">Loading plan…</p> : null}
    {query.data && (tab === "tasks" ? <div className="panel">
      {!tasks.length ? <p className="section-note">No tasks yet.</p> : <>
        <div className="choice-group plan-filters" role="group" aria-label="Status filter" ref={filterGroup}>
          {filters.map(value => <button type="button" key={value} aria-pressed={filter === value} onClick={() => setFilter(value)}>
            {value === "all" ? "All" : statusLabel[value]} <span>{count(value)}</span>
          </button>)}
        </div>
        {!visible.length ? <div className="plan-empty">
          <p>No tasks match this filter</p>
          <button type="button" className="button secondary" onClick={() => {
            focusNext.current = [activeFilter];
            setFilter("all");
          }}>Clear filter</button>
        </div> : <ul className="task-rows" aria-label="Tasks">{visible.map(t => {
        const linked = milestones.find(m => m.id === t.input.milestone_id)?.input.title;
        return <li key={t.id} id={`task-${t.id}`} data-status={t.input.status} data-selected={selectedTaskId === t.id || undefined}>
          <button type="button" id={`task-open-${t.id}`} className="task-title" aria-haspopup="dialog"
            onClick={event => openPanel(t, false, event.currentTarget)}>{t.input.title}</button>
          <span className="task-milestone">{linked ? <><span className="visually-hidden">Milestone: </span><span>{linked}</span></> : null}</span>
          <span className="task-due">{t.input.due_date ? <DueDate value={t.input.due_date} done={t.input.status === "done"} /> : null}</span>
          <StatusMenu task={t} disabled={busy} onChange={(status, trigger) => void changeStatus(t, status, trigger)} />
          <ActionMenu className="icon-button" label={`More actions for ${t.input.title}`} disabled={busy} items={[
            { label: "Edit task", onSelect: trigger => openPanel(t, true, trigger) },
            { label: "Delete task", danger: true, onSelect: trigger => deleteTask(t, trigger) },
          ]}><MoreIcon /></ActionMenu>
        </li>;
      })}</ul>}</>}
    </div> : <div className="panel">
      {milestone && <form className="form-fields milestone-form" onSubmit={e => {
        e.preventDefault();
        void run(() => desktop.saveProjectMilestone(projectId, originalMilestone?.id ?? null, originalMilestone?.revision ?? null, milestone), closeMilestone);
      }}>
        <fieldset disabled={busy}>
          <legend>Milestone</legend>
          <label>Milestone title<input autoFocus required value={milestone.title} onChange={e => setMilestone({ ...milestone, title: e.target.value })} />
          </label>
          <label>Target date<input type="date" value={milestone.target_date ?? ""} onChange={e => setMilestone({ ...milestone, target_date: e.target.value || null })} />
          </label>
          <label>Milestone state<select value={milestone.state} onChange={e => setMilestone({ ...milestone, state: e.target.value as MilestoneInput["state"] })}>{milestoneStates.map(s => <option key={s} value={s}>{milestoneLabel[s]}</option>)}</select>
          </label>
          <label>Position<input type="number" min="0" value={milestone.position} onChange={e => setMilestone({ ...milestone, position: Number(e.target.value) })} />
          </label>
          <div className="form-actions">
            <button className="button primary" type="submit">Save milestone</button>
            <button type="button" className="button secondary" onClick={closeMilestone}>Cancel</button>
          </div>
        </fieldset>
      </form>}
      {!milestones.length ? <p className="section-note">No milestones yet.</p> : <ol className="milestone-rows">{[...milestones].sort((a, b) => a.input.position - b.input.position || a.id.localeCompare(b.id)).map(m => {
        const linked = tasks.filter(t => t.input.milestone_id === m.id);
        return <li key={m.id}>
          <div className="milestone-summary">
            <h2>{m.input.title}</h2>
            <p className="plan-muted">{milestoneLabel[m.input.state]} · {linked.filter(t => t.input.status === "done").length}/{linked.length} tasks done{m.input.target_date ? <> · Target <CalendarDate value={m.input.target_date} /></> : null}</p>
          </div>
          <div className="row-actions">
            <button type="button" className="button secondary compact" disabled={busy} aria-label={`Edit ${m.input.title}`} onClick={event => {
              opener.current = event.currentTarget;
              setOriginalMilestone(m);
              setMilestone(m.input);
            }}>Edit</button>
            <button type="button" className="button secondary compact" disabled={busy} onClick={() => {
              if (window.confirm("Delete milestone? Linked tasks will be kept."))
                void run(() => desktop.deleteProjectMilestone(projectId, m.id, m.revision), () => { focusNext.current = []; });
            }}>Delete milestone</button>
          </div>
          {linked.length ? <ul className="roadmap-tasks">{linked.map(t => <li key={t.id}>
            <button type="button" aria-haspopup="dialog" onClick={event => openPanel(t, false, event.currentTarget)}>
              <span>{t.input.title}</span> <span className="plan-muted">{statusLabel[t.input.status]}</span>
            </button>
          </li>)}</ul> : null}
        </li>;
      })}</ol>}
    </div>)}
    {panel ? <TaskPanel key={`${panel.task?.id ?? "new"}/${panel.version}`} projectId={projectId} task={panelTask}
      startEditing={panel.editing} milestones={milestones} busy={busy} feedback={<>{problem}{status}</>}
      onSave={(original: ProjectTask | null, input: TaskInput) => run(async () =>
        store(await desktop.saveProjectTask(projectId, original?.id ?? null, original?.revision ?? null, input)))}
      onStatus={(task, status) => void changeStatus(task, status)}
      onDelete={task => deleteTask(task)} onInvalid={setError} onClose={closePanel} onOpenSession={onOpenSession} /> : null}
  </>;
}
