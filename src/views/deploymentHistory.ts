import type { DeploymentRecord } from "../desktop";

const pageSize = 25;

export function localDayKey(date: Date): string {
  const year = String(date.getFullYear()).padStart(4, "0");
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

export function localMidnight(day: string): Date {
  return new Date(`${day}T00:00:00`);
}

export function shiftLocalDay(day: string, offset: number): string {
  const date = localMidnight(day);
  date.setDate(date.getDate() + offset);
  return localDayKey(date);
}

export function isProviderDeployment(record: DeploymentRecord): boolean {
  return record.provider !== "gh" || record.external_id.startsWith("deployment:");
}

const compareText = (left: string, right: string) => left < right ? -1 : left > right ? 1 : 0;

export function pageDeployments(
  records: readonly DeploymentRecord[], day: string, matches: (record: DeploymentRecord) => boolean, page: number,
): { rows: DeploymentRecord[]; page: number; pageCount: number } {
  const start = localMidnight(day).getTime();
  const end = localMidnight(shiftLocalDay(day, 1)).getTime();
  const entries = records.flatMap((record) => {
    if (!isProviderDeployment(record) || !matches(record)) return [];
    const occurred = Date.parse(record.occurred_at);
    return occurred >= start && occurred < end ? [{ record, occurred }] : [];
  });
  entries.sort((left, right) => right.occurred - left.occurred
    || compareText(left.record.provider, right.record.provider)
    || compareText(left.record.external_id, right.record.external_id));
  const pageCount = Math.ceil(entries.length / pageSize);
  const index = Math.max(0, Math.min(page, pageCount - 1));
  return {
    rows: entries.slice(index * pageSize, (index + 1) * pageSize).map(({ record }) => record),
    page: index,
    pageCount,
  };
}
