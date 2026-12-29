import { useId } from "react";
import type { ProjectMilestone, ProjectTask } from "../desktop";
import { ActionMenu, MoreIcon } from "./ActionMenu";
import { CalendarDate } from "./DueDate";
import { StatusChip } from "./StatusChip";
import { milestoneLabel } from "./taskStatus";

type RoadmapProps = {
  /** In display order. */
  milestones: ProjectMilestone[];
  /** Every task in the project, so progress never depends on the filters in Tasks. */
  tasks: ProjectTask[];
  expanded: ReadonlySet<string>;
  busy: boolean;
  onToggle: (id: string) => void;
  onOpenTask: (task: ProjectTask, trigger: HTMLElement) => void;
  onEdit: (milestone: ProjectMilestone, trigger: HTMLElement) => void;
  onDelete: (milestone: ProjectMilestone, trigger: HTMLElement) => void;
};

export function Roadmap({ milestones, tasks, expanded, onToggle, ...actions }: RoadmapProps) {
  return <ol className="milestone-rows">
    {milestones.map((milestone) => (
      <MilestoneRow key={milestone.id} milestone={milestone} tasks={tasks.filter((task) => task.input.milestone_id === milestone.id)}
        open={expanded.has(milestone.id)} onToggle={() => onToggle(milestone.id)} {...actions} />
    ))}
  </ol>;
}

function MilestoneRow({ milestone, tasks, open, busy, onToggle, onOpenTask, onEdit, onDelete }: {
  milestone: ProjectMilestone;
  tasks: ProjectTask[];
  open: boolean;
  onToggle: () => void;
} & Pick<RoadmapProps, "busy" | "onOpenTask" | "onEdit" | "onDelete">) {
  const listId = useId();
  const { title, state, target_date } = milestone.input;
  const done = tasks.filter((task) => task.input.status === "done").length;
  const expanded = open && tasks.length > 0;
  return <li>
    <div className="milestone-summary">
      <h2>{tasks.length ? (
        <button type="button" className="milestone-toggle" aria-expanded={expanded} aria-controls={expanded ? listId : undefined}
          onClick={onToggle}>
          <svg aria-hidden="true" viewBox="0 0 12 12" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="1.6"><path d="m4.5 2.5 3.5 3.5-3.5 3.5" /></svg>
          <span>{title}</span>
        </button>
      ) : title}</h2>
      <p className="milestone-facts">
        <span className="visually-hidden">Milestone status: </span><span>{milestoneLabel[state]}</span>
        {target_date ? <span> · Target <CalendarDate value={target_date} /></span> : null}
      </p>
      <p className="milestone-count">{tasks.length ? `${done}/${tasks.length} tasks done` : "No tasks yet"}</p>
      {tasks.length ? <progress aria-label={`Tasks done in ${title}`} value={done} max={tasks.length} /> : null}
      <ActionMenu className="icon-button" label={`More actions for ${title}`} disabled={busy} items={[
        { label: "Edit milestone", onSelect: (trigger) => onEdit(milestone, trigger) },
        { label: "Delete milestone", danger: true, onSelect: (trigger) => onDelete(milestone, trigger) },
      ]}><MoreIcon /></ActionMenu>
    </div>
    {expanded ? <ul className="roadmap-tasks" id={listId} aria-label={`Tasks in ${title}`}>
      {tasks.map((task) => <li key={task.id}>
        <button type="button" aria-haspopup="dialog" onClick={(event) => onOpenTask(task, event.currentTarget)}>
          <span>{task.input.title}</span> <StatusChip status={task.input.status} />
        </button>
      </li>)}
    </ul> : null}
  </li>;
}
