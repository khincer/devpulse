import type { ProjectTask, TaskStatus } from "../desktop";
import { ActionMenu, type MenuItem } from "./ActionMenu";
import { StatusChip } from "./StatusChip";
import { statusLabel, taskStatuses } from "./taskStatus";

/** One choice per status. Choosing the current one does nothing. */
export function statusItems(task: ProjectTask, onChange: (status: TaskStatus, trigger: HTMLButtonElement) => void): MenuItem[] {
  return taskStatuses.map((value) => ({
    label: statusLabel[value],
    checked: value === task.input.status,
    onSelect: (trigger) => { if (value !== task.input.status) onChange(value, trigger); },
  }));
}

export function StatusMenu({ task, disabled, onChange }: {
  task: ProjectTask;
  disabled: boolean;
  onChange: (status: TaskStatus, trigger: HTMLButtonElement) => void;
}) {
  const { title, status } = task.input;
  return (
    <ActionMenu className="task-status" disabled={disabled}
      label={`Status of ${title}: ${statusLabel[status]}`}
      items={statusItems(task, onChange)}>
      <StatusChip status={status} />
      <svg aria-hidden="true" viewBox="0 0 12 12" width="10" height="10" fill="none" stroke="currentColor" strokeWidth="1.6"><path d="m2.5 4.5 3.5 3.5 3.5-3.5" /></svg>
    </ActionMenu>
  );
}
