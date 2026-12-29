import type { TaskStatus } from "../desktop";
import { statusLabel } from "./taskStatus";

export function StatusChip({ status }: { status: TaskStatus }) {
  return <span className="status-chip" data-status={status}>{statusLabel[status]}</span>;
}
