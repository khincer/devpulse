import type { UseQueryResult } from "@tanstack/react-query";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import type { GitStatusReport, ProjectSnapshot, SnapshotDiff } from "../desktop";
import { desktop } from "../desktop";
import { ErrorNotice, Icon } from "../ui";
import { SnapshotTrack } from "./SnapshotTrack";

const longTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "medium" });
const counts = [
  ["staged", "Staged"], ["unstaged", "Unstaged"], ["untracked", "Untracked"],
  ["conflicted", "Conflicts"], ["ahead", "Ahead"], ["behind", "Behind"],
] as const;

function GitReport({ git, showCounts }: { git: GitStatusReport; showCounts: boolean }) {
  const missingDivergence = git.upstream ? "Unavailable" : "n/a";
  return (
    <>
      <div className="git-ref">
        <span className="icon-tile"><Icon name="branch" size={20} /></span>
        <div>
          <span className="label">Branch</span>
          <strong>{git.branch ?? "Detached HEAD"}</strong>
        </div>
        <code title={git.head ?? undefined}>{git.head?.slice(0, 10) ?? "No commits yet"}</code>
      </div>
      {showCounts ? <dl className="working-summary">
        <div><dt>Staged</dt><dd data-zero={git.staged === 0 || undefined}>{git.staged}</dd></div>
        <div><dt>Unstaged</dt><dd data-zero={git.unstaged === 0 || undefined}>{git.unstaged}</dd></div>
        <div><dt>Untracked</dt><dd data-zero={git.untracked === 0 || undefined}>{git.untracked}</dd></div>
        <div><dt>Conflicts</dt><dd data-zero={git.conflicted === 0 || undefined}>{git.conflicted}</dd></div>
      </dl> : null}
      <dl className="drift-summary">
        <div><dt>Upstream</dt><dd>{git.upstream ?? "Not configured"}</dd></div>
        <div><dt>Ahead</dt><dd>{git.divergence_known ? git.ahead : missingDivergence}</dd></div>
        <div><dt>Behind</dt><dd>{git.divergence_known ? git.behind : missingDivergence}</dd></div>
      </dl>
    </>
  );
}

function DiffSummary({ diff }: { diff: SnapshotDiff }) {
  const refs = [
    diff.branch_changed ? "Branch changed" : "",
    diff.head_changed ? "Commit changed" : "",
    diff.upstream_changed ? "Upstream changed" : "",
  ].filter(Boolean);
  const deltas = counts.flatMap(([key, label]) => {
    if (!diff.divergence_known && (key === "ahead" || key === "behind")) return [];
    const value = diff[key];
    return value ? [`${label} ${value > 0 ? "+" : ""}${value}`] : [];
  });
  const items = [...refs, ...deltas];
  return (
    <>
      {items.length ? (
        <ul className="diff-list">{items.map((item) => <li key={item}>{item}</li>)}</ul>
      ) : <p className="comparison-note">No changes in the recorded Git summary.</p>}
      {!diff.divergence_known && <p className="comparison-note">Ahead and behind counts cannot be compared.</p>}
    </>
  );
}

function ComparisonResult({ projectId, previousId, currentId }: {
  projectId: string;
  previousId: string;
  currentId: string;
}) {
  const diff = useQuery({
    queryKey: ["snapshot-comparison", projectId, previousId, currentId],
    queryFn: () => desktop.compareSnapshots(projectId, previousId, currentId),
    staleTime: Infinity,
  });
  return (
    <>
      {diff.isPending ? <p className="comparison-note" role="status">Comparing snapshots…</p> : null}
      <ErrorNotice error={diff.error} />
      {diff.data ? <DiffSummary diff={diff.data} /> : null}
      {diff.isSuccess && !diff.data ? <p className="comparison-note">A snapshot is no longer available.</p> : null}
    </>
  );
}

export type SnapshotSelection = {
  /** Empty follows the latest snapshot as new ones arrive. */
  id: string;
  /** Set only by a click on a bar, so a refresh never fades the details. */
  pickedId?: string;
};

export function SnapshotPanel({ projectId, trusted, history, selection, onSelect }: {
  projectId: string;
  trusted: boolean;
  history: UseQueryResult<ProjectSnapshot[]>;
  selection: SnapshotSelection;
  onSelect: (selection: SnapshotSelection) => void;
}) {
  const [comparedId, setComparedId] = useState<string>();
  const snapshots = history.data ?? [];
  const latest = snapshots[0];
  const current = snapshots.find((snapshot) => snapshot.id === selection.id) ?? latest;
  const previous = current ? snapshots[snapshots.indexOf(current) + 1] : undefined;
  const historical = current !== latest;
  const comparing = current !== undefined && comparedId === current.id;
  const target = (id: string) => id === latest?.id ? "" : id;

  return (
    <section className="panel snapshot-panel" aria-label="Snapshot history">
      <div className="panel-heading"><h2>{trusted ? "Snapshot history" : "Saved captures"}</h2></div>
      {history.isPending ? (
        <p className="section-note" role="status">Loading snapshot history…</p>
      ) : history.isError ? (
        <div className="request-error">
          <ErrorNotice error={history.error} />
          <button className="button secondary" type="button" onClick={() => void history.refetch()}>Retry history</button>
        </div>
      ) : current ? (
        <>
          <SnapshotTrack snapshots={snapshots} selectedId={current.id}
            onSelect={(id) => { if (id !== current.id) onSelect({ id: target(id), pickedId: id }); }} />
          <div className="snapshot-controls">
            <p className="snapshot-viewing">
              <strong data-historical={historical || undefined}>{historical ? "Historical snapshot" : trusted ? "Latest snapshot" : "Most recent saved capture"}</strong>
              <time dateTime={current.captured_at}>{longTime.format(new Date(current.captured_at))}</time>
            </p>
            <select aria-label="Snapshot history" value={current.id}
              onChange={(event) => onSelect({ id: target(event.target.value) })}>
              {snapshots.map((snapshot) => (
                <option value={snapshot.id} key={snapshot.id}>
                  {longTime.format(new Date(snapshot.captured_at))}{snapshot.id === latest?.id ? " (latest)" : ""}
                </option>
              ))}
            </select>
            {previous ? (
              <button className="button secondary" type="button" aria-expanded={comparing}
                aria-controls="snapshot-comparison"
                onClick={() => setComparedId(comparing ? undefined : current.id)}>
                Compare with previous
              </button>
            ) : null}
          </div>
          <div id="snapshot-comparison" className="comparison" hidden={!comparing || !previous}>
            {comparing && previous ? (
              <ComparisonResult projectId={projectId} currentId={current.id} previousId={previous.id} key={current.id} />
            ) : null}
          </div>
          <div key={current.id} role="group"
            className={selection.pickedId === current.id ? "snapshot-details snapshot-details-picked" : "snapshot-details"}
            aria-label={historical ? "Historical snapshot details" : "Latest snapshot details"}>
            {historical ? (
              <p className="historical-note">This is a saved state, not your current working tree.</p>
            ) : null}
            {/* StatusPanel already shows the latest counts, or explains why they are hidden. */}
            <GitReport git={current.git} showCounts={historical} />
          </div>
        </>
      ) : (
        <div className="snapshot-empty">
          <strong>No snapshots yet</strong>
          <p>Each snapshot you capture appears here as a bar.</p>
        </div>
      )}
    </section>
  );
}
