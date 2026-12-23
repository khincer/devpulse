import { useRef } from "react";
import type { KeyboardEvent } from "react";
import type { GitStatusReport, ProjectSnapshot } from "../desktop";

const SLOTS = 36;
const MIN_HEIGHT = 6;
const MAX_HEIGHT = 40;
const EDGE = 3;

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export const changedCount = (git: GitStatusReport) => git.staged + git.unstaged + git.untracked + git.conflicted;

function describe(git: GitStatusReport): string {
  const total = changedCount(git);
  if (total === 0) return "Clean working tree";
  const parts = [`${git.staged} staged`, `${git.unstaged} unstaged`, `${git.untracked} untracked`];
  if (git.conflicted > 0) parts.push(`${git.conflicted} conflicts`);
  return parts.join(" · ");
}

/**
 * One bar per saved snapshot, oldest on the left. Height is the number of
 * changed files, scaled to the busiest snapshot shown. Each bar selects its
 * snapshot, so the strip works as the history control as well as a summary.
 */
export function SnapshotTrack({ snapshots, selectedId, onSelect }: {
  /** Newest first, as stored. */
  snapshots: ProjectSnapshot[];
  selectedId: string;
  onSelect: (id: string) => void;
}) {
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);
  const shown = snapshots.slice(0, SLOTS).reverse();
  const busiest = Math.max(1, ...shown.map((snapshot) => changedCount(snapshot.git)));
  const latestId = snapshots[0]?.id;

  function move(event: KeyboardEvent<HTMLDivElement>) {
    const index = buttons.current.findIndex((button) => button === document.activeElement);
    if (index < 0) return;
    const next = event.key === "ArrowRight" ? Math.min(index + 1, shown.length - 1)
      : event.key === "ArrowLeft" ? Math.max(index - 1, 0)
      : event.key === "Home" ? 0
      : event.key === "End" ? shown.length - 1
      : undefined;
    if (next === undefined) return;
    event.preventDefault();
    buttons.current[next]?.focus();
  }

  return (
    <>
      <div className="snapshot-track" role="group" aria-label="Snapshot history, oldest to newest" onKeyDown={move}>
        {Array.from({ length: SLOTS - shown.length }, (_, index) => (
          <span key={`empty-${index}`} className="snapshot-track-empty" aria-hidden="true" />
        ))}
        {shown.map((snapshot, index) => {
          const total = changedCount(snapshot.git);
          const latest = snapshot.id === latestId;
          const time = when.format(new Date(snapshot.captured_at));
          const edge = index < EDGE ? "start" : index >= shown.length - EDGE ? "end" : undefined;
          return (
            <button key={snapshot.id} type="button" className="snapshot-bar"
              ref={(element) => { buttons.current[index] = element; }}
              aria-pressed={snapshot.id === selectedId}
              aria-label={`${time}: ${total === 0 ? "Clean" : `${total} changed ${total === 1 ? "file" : "files"}`}${latest ? " (latest)" : ""}`}
              tabIndex={snapshot.id === selectedId ? 0 : -1}
              data-latest={latest || undefined} data-edge={edge}
              style={{ height: `${Math.max(MIN_HEIGHT, Math.round((total / busiest) * (MAX_HEIGHT - MIN_HEIGHT)) + MIN_HEIGHT)}px` }}
              onClick={() => onSelect(snapshot.id)}>
              <span className="snapshot-tip" aria-hidden="true">
                <b>{time}{latest ? " · latest" : ""}</b>
                <span>{describe(snapshot.git)}</span>
              </span>
            </button>
          );
        })}
      </div>
      <div className="snapshot-track-caption">
        <span>Each bar is one saved snapshot. Height is the number of changed files. Click one to view it.</span>
        <span className="snapshot-track-legend">
          <span><i data-key="viewing" />Viewing</span>
          <span><i data-key="latest" />Latest</span>
        </span>
      </div>
    </>
  );
}
