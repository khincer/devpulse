import type { ReactNode } from "react";
import type { UseQueryResult } from "@tanstack/react-query";
import type { ProjectSnapshot } from "../desktop";
import { Icon } from "../ui";

const clock = new Intl.DateTimeFormat(undefined, { timeStyle: "short" });
const dateAndClock = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

function capturedTime(value: string) {
  const captured = new Date(value);
  const today = captured.toDateString() === new Date().toDateString();
  return today ? `today at ${clock.format(captured)}` : dateAndClock.format(captured);
}

function missingStatus(trusted: boolean, history: UseQueryResult<ProjectSnapshot[]>) {
  if (!trusted) {
    return {
      title: "This folder isn't trusted yet",
      // Moving a project keeps its snapshots, and they don't record which folder they describe.
      text: `Devpulse needs your trust to read Git here.${history.data?.length
        ? " Earlier counts are hidden because they may describe a previous folder." : ""}`,
    };
  }
  if (history.data && !history.isError) {
    return {
      title: "No Git status recorded",
      text: "Capture a snapshot to record your branch, local changes, and upstream drift.",
    };
  }
  return history.isError
    ? { title: "Git status couldn't be loaded", text: "Saved snapshots could not be read. Retry from Snapshot history." }
    : { title: "Loading Git status…", text: "Reading saved snapshots for this project." };
}

/** Always describes the newest snapshot, whichever one the history panel is showing. */
export function StatusPanel({ trusted, history, action, children }: {
  trusted: boolean;
  history: UseQueryResult<ProjectSnapshot[]>;
  action: ReactNode;
  /** Progress and errors for the action. */
  children?: ReactNode;
}) {
  const latest = trusted ? history.data?.[0] : undefined;
  if (!latest) {
    const { title, text } = missingStatus(trusted, history);
    return (
      <section className="panel status-panel" aria-label="Git status">
        <div className="status-message" role="status"><h2>{title}</h2><p>{text}</p></div>
        <div className="status-action">{action}</div>
        {children}
      </section>
    );
  }
  const { git } = latest;
  const counts = [
    ["Staged", git.staged], ["Unstaged", git.unstaged], ["Untracked", git.untracked], ["Conflicts", git.conflicted],
  ] as const;
  return (
    <section className="panel status-panel status-panel-counts" aria-label="Git status">
      <ul aria-label="Latest Git status">
        <li className="status-source">
          <strong><Icon name="branch" size={17} />{git.branch ?? "Detached HEAD"}</strong>
          <span>Captured <time dateTime={latest.captured_at}>{capturedTime(latest.captured_at)}</time></span>
        </li>
        {counts.map(([label, value]) => (
          <li key={label} data-zero={value === 0 || undefined}
            className={label === "Conflicts" && value > 0 ? "status-count warning-text" : "status-count"}>
            <b>{value}</b> <span>{label}</span>
          </li>
        ))}
      </ul>
      <div className="status-action">{action}</div>
      {children}
    </section>
  );
}
