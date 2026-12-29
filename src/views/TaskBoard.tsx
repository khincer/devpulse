import { useId, useState, type DragEvent } from "react";
import type { ProjectTask, TaskStatus } from "../desktop";
import { ActionMenu } from "./ActionMenu";
import { DueDate } from "./DueDate";
import { statusItems } from "./StatusMenu";
import { statusLabel, taskStatuses } from "./taskStatus";

type TaskBoardProps = {
  tasks: ProjectTask[];
  selectedTaskId?: string;
  busy: boolean;
  milestoneTitle: (task: ProjectTask) => string | undefined;
  onOpenTask: (task: ProjectTask, trigger: HTMLElement) => void;
  /** The card stays in its lane until the plan itself changes, so a failed move needs no undo. */
  onMove: (task: ProjectTask, status: TaskStatus, method: "drag" | "menu") => void;
};

export function TaskBoard({ tasks, onMove, ...card }: TaskBoardProps) {
  const [draggedId, setDraggedId] = useState<string | null>(null);
  const [target, setTarget] = useState<TaskStatus | null>(null);
  const dragged = tasks.find((task) => task.id === draggedId);

  function endDrag() {
    setDraggedId(null);
    setTarget(null);
  }
  return (
    <div className="task-board" role="group" aria-label="Task board" tabIndex={0}>
      {taskStatuses.map((status) => {
        const accepts = !card.busy && dragged !== undefined && dragged.input.status !== status;
        return <Lane key={status} status={status} tasks={tasks.filter((task) => task.input.status === status)}
          isTarget={accepts && target === status} draggedId={draggedId}
          onDragOver={(event) => {
            if (!accepts) return;
            event.preventDefault();
            event.dataTransfer.dropEffect = "move";
            setTarget(status);
          }}
          onDragLeave={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setTarget(null);
          }}
          onDrop={(event) => {
            if (!accepts) return;
            event.preventDefault();
            endDrag();
            onMove(dragged, status, "drag");
          }}
          onDragStart={setDraggedId} onDragEnd={endDrag} onMove={onMove} {...card} />;
      })}
    </div>
  );
}

type LaneProps = Omit<TaskBoardProps, "tasks"> & {
  status: TaskStatus;
  tasks: ProjectTask[];
  isTarget: boolean;
  draggedId: string | null;
  onDragStart: (id: string) => void;
  onDragEnd: () => void;
} & Record<"onDragOver" | "onDragLeave" | "onDrop", (event: DragEvent<HTMLElement>) => void>;

function Lane({ status, tasks, isTarget, draggedId, selectedTaskId, busy, milestoneTitle, onOpenTask, onMove, onDragStart, onDragEnd, ...drop }: LaneProps) {
  const headingId = useId();
  return (
    <section className="task-lane" aria-labelledby={headingId} data-target={isTarget || undefined} {...drop}>
      <h2 id={headingId}>{statusLabel[status]} <span>{tasks.length}</span></h2>
      {tasks.length ? <ul>{tasks.map((task) => {
        const { title, due_date } = task.input;
        const milestone = milestoneTitle(task);
        return (
          <li key={task.id} id={`task-${task.id}`} className="task-card" draggable={!busy}
            data-selected={selectedTaskId === task.id || undefined} data-dragged={draggedId === task.id || undefined}
            onDragStart={(event) => {
              event.dataTransfer.effectAllowed = "move";
              event.dataTransfer.setData("application/x-devpulse-task", task.id);
              onDragStart(task.id);
            }} onDragEnd={onDragEnd}>
            <button type="button" id={`task-open-${task.id}`} className="task-card-title" aria-haspopup="dialog"
              onClick={(event) => onOpenTask(task, event.currentTarget)}>{title}</button>
            <ActionMenu className="icon-button" label={`Move ${title}, now ${statusLabel[status]}`} disabled={busy}
              items={statusItems(task, (next) => onMove(task, next, "menu"))}>
              <svg aria-hidden="true" viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round"><path d="M2.5 5.5h11m-3-3 3 3-3 3M13.5 11h-11m3-2.5L2.5 11l3 2.5" /></svg>
            </ActionMenu>
            {milestone || due_date ? <p className="task-card-facts">
              {milestone ? <span><span className="visually-hidden">Milestone: </span><span>{milestone}</span></span> : null}
              {due_date ? <DueDate value={due_date} done={status === "done"} /> : null}
            </p> : null}
          </li>
        );
      })}</ul> : <p className="task-lane-empty">No tasks</p>}
    </section>
  );
}
