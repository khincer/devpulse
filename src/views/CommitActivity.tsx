import { useId, useRef, useState, type KeyboardEvent } from "react";
import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import type { GitCommitActivity, GitCommitDay } from "../bindings";
import { ErrorNotice } from "../ui";
import "./CommitActivity.css";

type ProjectRef = { id: string; root_path: string };

export const commitActivityKey = (project: ProjectRef) =>
  ["git-commit-activity", project.id, project.root_path] as const;

// The backend sends calendar days, so format them without shifting the time zone.
const fullDay = new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric", year: "numeric", timeZone: "UTC" });
const plainDay = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" });
const weekdayName = new Intl.DateTimeFormat(undefined, { weekday: "short", timeZone: "UTC" });
const monthName = new Intl.DateTimeFormat(undefined, { month: "short", timeZone: "UTC" });
const format = (formatter: Intl.DateTimeFormat, date: string) => formatter.format(new Date(`${date}T00:00:00Z`));

/** The fewest commits for each shade. Labels and shading both come from this list. */
const levelStarts = [0, 1, 3, 6, 10];
const levels = levelStarts.map((start, index) => {
  const next = levelStarts[index + 1];
  if (next === undefined) return `${start}+`;
  return next - start === 1 ? `${start}` : `${start}–${next - 1}`;
});
const level = (commits: number) => levelStarts.filter((start) => commits >= start).length - 1;
const plural = (count: number) => `${count.toLocaleString()} ${count === 1 ? "commit" : "commits"}`;
const isUnavailable = (day: GitCommitDay) => !day.complete && day.commits === 0;

/** Tooltips open inward near the sides so they stay inside the panel. */
const EDGE = 8;

function describe(day: GitCommitDay): string {
  if (isUnavailable(day)) return "Unavailable in this shallow clone";
  if (!day.complete) return `At least ${plural(day.commits)}`;
  return day.commits ? plural(day.commits) : "No commits";
}

function byWeek(days: GitCommitDay[]): GitCommitDay[][] {
  return Array.from({ length: Math.ceil(days.length / 7) }, (_, week) => days.slice(week * 7, week * 7 + 7));
}

/** A month is named at its first week, unless the next name would run into it. */
function monthLabels(weeks: GitCommitDay[][]): { month: string; week: number }[] {
  const starts = weeks.map((week, index) => ({ month: format(monthName, week[0].date), week: index }))
    .filter(({ month }, index, all) => index === 0 || all[index - 1].month !== month);
  return starts.filter(({ week }, index) => index + 1 === starts.length || starts[index + 1].week - week > 2);
}

function ActivityGraph({ days, weeks }: { days: GitCommitDay[]; weeks: GitCommitDay[][] }) {
  const cells = useRef<(HTMLSpanElement | null)[]>([]);
  const last = days.length - 1;
  const [current, setCurrent] = useState(last);

  function move(event: KeyboardEvent<HTMLDivElement>) {
    const steps: Record<string, number> = { ArrowLeft: current - 7, ArrowRight: current + 7, ArrowUp: current - 1, ArrowDown: current + 1, Home: 0, End: last };
    const next = steps[event.key];
    if (next === undefined) return;
    event.preventDefault();
    if (days[next]) cells.current[next]?.focus();
  }

  return <div className="activity-graph" role="group" aria-label="Commits per day, oldest to newest" onKeyDown={move}>
    {monthLabels(weeks).map(({ month, week }) => (
      <span key={week} aria-hidden="true" style={{ gridArea: `1 / ${week + 2}` }}>{month}</span>
    ))}
    {weeks[0].map(({ date }, index) => index % 2 === 1 && (
      <span key={date} className="activity-weekday" aria-hidden="true" style={{ gridArea: `${index + 2} / 1` }}>{format(weekdayName, date)}</span>
    ))}
    {days.map((day, index) => {
      const week = Math.floor(index / 7);
      const date = format(fullDay, day.date);
      return <span key={day.date} className="activity-day" role="img" aria-label={`${date}: ${describe(day)}`}
        ref={(element) => { cells.current[index] = element; }}
        tabIndex={index === current ? 0 : -1} onFocus={() => setCurrent(index)}
        data-level={isUnavailable(day) ? "unavailable" : level(day.commits)}
        data-edge={week < EDGE ? "start" : week >= weeks.length - EDGE ? "end" : undefined}
        style={{ gridArea: `${index % 7 + 2} / ${week + 2}` }}>
        <span className="activity-tip" aria-hidden="true"><b>{describe(day)}</b> {date}</span>
      </span>;
    })}
  </div>;
}

function WeekTable({ weeks }: { weeks: GitCommitDay[][] }) {
  return <div className="activity-weeks" role="region" aria-label="Weekly commits, scrollable" tabIndex={0}>
    <table aria-label="Commits per week">
      <thead><tr><th scope="col">Week of</th><th scope="col">Commits</th></tr></thead>
      <tbody>
        {weeks.slice().reverse().map((week) => {
          const commits = week.reduce((sum, day) => sum + day.commits, 0);
          const complete = week.every((day) => day.complete);
          return <tr key={week[0].date}>
            <th scope="row">{format(plainDay, week[0].date)}</th>
            <td>{complete ? commits : commits ? `At least ${commits}` : "Unavailable"}</td>
          </tr>;
        })}
      </tbody>
    </table>
  </div>;
}

export function useCommitActivity(
  project: ProjectRef & { trusted: boolean },
  load: (projectId: string) => Promise<GitCommitActivity>,
) {
  return useQuery({
    queryKey: commitActivityKey(project),
    enabled: project.trusted,
    queryFn: () => load(project.id),
    refetchOnWindowFocus: false,
    retry: false,
  });
}

export function CommitActivity({ activity }: { activity: UseQueryResult<GitCommitActivity> }) {
  const heading = useId();
  const [asTable, setAsTable] = useState(false);
  const days = activity.data?.days ?? [];
  const weeks = byWeek(days);
  const total = days.reduce((sum, day) => sum + day.commits, 0);
  const missing = days.filter((day) => !day.complete).at(-1);
  return <section className="panel commit-activity" aria-labelledby={heading}>
    <div className="panel-heading">
      <div>
        <h2 id={heading}>Commit activity</h2>
        {days.length > 0 && <p>{missing ? "At least " : ""}{plural(total)} in {weeks.length} {weeks.length === 1 ? "week" : "weeks"}, all authors</p>}
      </div>
      {days.length > 0 && <button type="button" className="button secondary" onClick={() => setAsTable(!asTable)}>
        {asTable ? "View as graph" : "View as table"}
      </button>}
    </div>
    {activity.isPending && <p className="section-note" role="status">Counting commits…</p>}
    {activity.isError && <div className="request-error">
      <p>Commit counts could not be loaded.</p>
      <ErrorNotice error={activity.error} />
      <button type="button" className="button secondary" onClick={() => void activity.refetch()}>Retry</button>
    </div>}
    {days.length > 0 && <>
      {asTable ? <WeekTable weeks={weeks} /> : <>
        <ActivityGraph key={days[0].date} days={days} weeks={weeks} />
        <ul className="activity-legend" aria-label="Commits per day by shade">
          {levels.map((label, index) => <li key={label}><i data-level={index} />{label}</li>)}
          {days.some(isUnavailable) && <li aria-label="Unavailable"><i data-level="unavailable" />Unavailable</li>}
        </ul>
      </>}
      {missing && <p className="activity-note">
        This is a shallow clone. Commits through {format(plainDay, missing.date)} may be missing.
      </p>}
    </>}
  </section>;
}
