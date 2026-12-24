import type { ProjectTask, TaskStatus } from "../desktop";
import { ActionMenu } from "./ActionMenu";
import { statusLabel, taskStatuses } from "./taskStatus";

export function StatusMenu({ task, disabled, onChange }: {
  task: ProjectTask;
  disabled: boolean;
  onChange: (status: TaskStatus, trigger: HTMLButtonElement) => void;
}) {
  const { title, status } = task.input;
  return (
    <ActionMenu className={`task-status task-status-${status}`} disabled={disabled}
      label={`Status of ${title}: ${statusLabel[status]}`}
      items={taskStatuses.map((value) => ({
        label: statusLabel[value],
        checked: value === status,
        onSelect: (trigger) => { if (value !== status) onChange(value, trigger); },
      }))}>
      <span>{statusLabel[status]}</span>
      <svg aria-hidden="true" viewBox="0 0 12 12" width="10" height="10" fill="none" stroke="currentColor" strokeWidth="1.6"><path d="m2.5 4.5 3.5 3.5 3.5-3.5" /></svg>
    </ActionMenu>
  );
}
