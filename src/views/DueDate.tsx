const day = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" });
const dayWithYear = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", year: "numeric" });
const halfYear = 183 * 86_400_000;

/** Today as YYYY-MM-DD in local time, comparable with saved due dates. */
export function localDate(date: Date) {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
}

/** A saved calendar date. The year appears on request, or once the day alone could be read as another year's. An unreadable value is shown as saved. */
export function CalendarDate({ value, withYear }: { value: string; withYear?: boolean }) {
  const date = new Date(`${value}T00:00`);
  if (Number.isNaN(date.getTime())) return <>{value}</>;
  const format = withYear || Math.abs(date.getTime() - Date.now()) > halfYear ? dayWithYear : day;
  return <time dateTime={value}>{format.format(date)}</time>;
}

export function DueDate({ value, done }: { value: string; done?: boolean }) {
  const late = !done && value < localDate(new Date());
  return <span className={late ? "warning-text" : undefined}>{late ? "Overdue, " : "Due "}<CalendarDate value={value} /></span>;
}
