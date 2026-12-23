import { PlanningSummary } from "./PlanningSummary";
import { useState } from "react";
import { useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { GitStatusReport, Project, SnapshotDiff } from "../desktop";
import { desktop } from "../desktop";
import { displayPath, ErrorNotice, Icon } from "../ui";
import { DeliveryStatus } from "./DeliveryStatus";
import { agentSharingKey, agentSharingMutationKey, ProjectAgentSharing } from "./ProjectAgentSharing";
import { ProjectNotes } from "./ProjectNotes";
import { SnapshotTrack, changedCount } from "./SnapshotTrack";
import { TerraformCheck, terraformCheckKey } from "./TerraformCheck";
import type { ActionsRunSelection } from "./actionsDiagram";

export const projectsKey = ["projects"] as const;
export const snapshotsKey = (projectId: string) => ["snapshots", projectId] as const;

const longTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "medium" });
const counts = [
  ["staged", "Staged"], ["unstaged", "Unstaged"], ["untracked", "Untracked"],
  ["conflicted", "Conflicts"], ["ahead", "Ahead"], ["behind", "Behind"],
] as const;

function GitReport({ git }: { git: GitStatusReport }) {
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
      <dl className="working-summary">
        <div><dt>Staged</dt><dd data-zero={git.staged === 0 || undefined}>{git.staged}</dd></div>
        <div><dt>Unstaged</dt><dd data-zero={git.unstaged === 0 || undefined}>{git.unstaged}</dd></div>
        <div><dt>Untracked</dt><dd data-zero={git.untracked === 0 || undefined}>{git.untracked}</dd></div>
        <div><dt>Conflicts</dt><dd data-zero={git.conflicted === 0 || undefined}>{git.conflicted}</dd></div>
      </dl>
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

function Comparison({ projectId, previousId, currentId }: {
  projectId: string;
  previousId: string;
  currentId: string;
}) {
  const [expanded, setExpanded] = useState(false);
  const diff = useQuery({
    queryKey: ["snapshot-comparison", projectId, previousId, currentId],
    queryFn: () => desktop.compareSnapshots(projectId, previousId, currentId),
    enabled: expanded,
    staleTime: Infinity,
  });
  return (
    <div className="comparison">
      <button className="button secondary" type="button" aria-expanded={expanded} aria-controls="snapshot-comparison"
        onClick={() => setExpanded((value) => !value)}>
        Compare with previous
      </button>
      <div id="snapshot-comparison" hidden={!expanded}>
        {diff.isPending ? <p className="comparison-note" role="status">Comparing snapshots…</p> : null}
        <ErrorNotice error={diff.error} />
        {diff.data ? <DiffSummary diff={diff.data} /> : null}
        {diff.isSuccess && !diff.data ? <p className="comparison-note">A snapshot is no longer available.</p> : null}
      </div>
    </div>
  );
}

export function ProjectOverview({ project, onOpenRun, onChangeFolder, isChangingFolder, folderChangeError, onRemove, isRemoving, removeError, onOpenPlan }: {
  onOpenPlan?: () => void;
  project: Project;
  onOpenRun: (selection: ActionsRunSelection) => void;
  onChangeFolder: () => void;
  isChangingFolder: boolean;
  folderChangeError: Error | null;
  onRemove: () => void;
  isRemoving: boolean;
  removeError: Error | null;
}) {
  const client = useQueryClient();
  const [snapshotId, setSnapshotId] = useState("");
  const path = displayPath(project.root_path);
  const history = useQuery({
    queryKey: snapshotsKey(project.id),
    queryFn: () => desktop.listSnapshots(project.id),
  });

  const trustMutationKey = ["set-project-trust", project.id] as const;
  const changingTrust = useIsMutating({ mutationKey: trustMutationKey, exact: true }) > 0;
  const savingSharing = useIsMutating({ mutationKey: agentSharingMutationKey(project.id), exact: true }) > 0;
  const trust = useMutation({
    mutationKey: trustMutationKey,
    mutationFn: (trusted: boolean) => desktop.setProjectTrust(project.id, trusted),
    onSuccess: async (next) => {
      const checkFilter = { queryKey: terraformCheckKey(next.id, next.root_path), exact: true };
      const sharingFilter = { queryKey: agentSharingKey(next.id, next.root_path), exact: true };
      if (!next.trusted) await Promise.all([client.cancelQueries(checkFilter), client.cancelQueries(sharingFilter)]);
      client.setQueryData<Project[]>(projectsKey, (projects) =>
        projects?.map((item) => item.id === next.id && item.root_path === next.root_path ? next : item),
      );
      if (!next.trusted) {
        client.setQueryData(checkFilter.queryKey, null);
        client.removeQueries(sharingFilter);
      }
    },
  });

  const capture = useMutation({
    mutationFn: () => desktop.captureSnapshot(project.id),
    onSuccess: async () => {
      setSnapshotId("");
      await client.invalidateQueries({ queryKey: snapshotsKey(project.id) });
    },
  });

  const snapshots = history.data ?? [];
  const current = snapshots.find((snapshot) => snapshot.id === snapshotId) ?? snapshots[0];
  const latest = snapshots[0];
  const previous = current ? snapshots[snapshots.indexOf(current) + 1] : undefined;
  const status = !current ? "No saved data"
    : current.git.conflicted > 0 ? "Conflicts present"
    : changedCount(current.git) > 0 ? "Working tree changes"
    : "Clean working tree";
  const busy = capture.isPending || changingTrust || isChangingFolder || isRemoving || savingSharing;

  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <p className="eyebrow">Project workspace</p>
          <h1>{project.name}</h1>
          <p className="path">{path}</p>
        </div>
        <div className="project-heading-actions">
          <button type="button" className="button secondary" disabled={busy} onClick={() => {
            trust.reset();
            capture.reset();
            onChangeFolder();
          }}>
            {isChangingFolder ? "Changing folder…" : "Change folder"}
          </button>
          {project.trusted && (
            <button type="button" className="button primary" disabled={busy} onClick={() => {
              trust.reset();
              capture.mutate();
            }}>
              <Icon name="snapshot" size={17} />
              {capture.isPending ? "Capturing…" : "Capture snapshot"}
            </button>
          )}
        </div>
      </header>

      <ErrorNotice error={folderChangeError ?? trust.error ?? capture.error} />
      {capture.isSuccess ? <p className="save-status" role="status">Snapshot saved.</p> : null}

      <div className="split-layout">
      <div className="split-main">
      <section className="panel snapshot-panel" aria-label="Git snapshot">
        <div className="panel-heading">
          <div>
            <p className="eyebrow">Git status</p>
            <h2>Git snapshot</h2>
          </div>
          <span className={current && current.git.conflicted > 0 ? "snapshot-state warning-text" : "snapshot-state"}>{status}</span>
        </div>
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
              onSelect={(id) => setSnapshotId(id === latest.id ? "" : id)} />
            <p className="section-note">Recorded Git status from <time dateTime={current.captured_at}>{longTime.format(new Date(current.captured_at))}</time>.{current.id !== latest.id ? <> <span className="status-pill" data-tone="idle">Not the latest</span></> : null}</p>
            <GitReport git={current.git} />
            <div className="history-control">
              <label htmlFor="snapshot-history">
                <Icon name="clock" size={16} />
                <span>Snapshot history</span>
              </label>
              <select id="snapshot-history" value={current.id} onChange={(event) => setSnapshotId(event.target.value === latest.id ? "" : event.target.value)}>
                {snapshots.map((snapshot) => (
                  <option value={snapshot.id} key={snapshot.id}>
                    {longTime.format(new Date(snapshot.captured_at))}{snapshot.id === latest.id ? " (latest)" : ""}
                  </option>
                ))}
              </select>
            </div>
            {previous ? (
              <Comparison projectId={project.id} currentId={current.id} previousId={previous.id} key={current.id} />
            ) : null}
          </>
        ) : (
          <div className="snapshot-empty">
            <strong>No snapshots yet</strong>
            <p>{project.trusted ? "Capture a snapshot to record your branch, local changes, and upstream drift." : "Trust this folder before capturing its Git status."}</p>
          </div>
        )}
      </section>
      <ProjectNotes projectId={project.id} getProjectNote={desktop.getProjectNote} saveProjectNote={desktop.saveProjectNote} />
      </div>

      <div className="split-rail">
        {onOpenPlan ? <PlanningSummary projectId={project.id} onOpenPlan={onOpenPlan} /> : null}
        <DeliveryStatus project={project} onOpenRun={onOpenRun} />
        <TerraformCheck project={project} />
        <div className="trust-strip">
          <Icon name="lock" size={18} />
          <div role="status">
            <strong>{project.trusted ? "Trusted folder" : "Folder not trusted"}</strong>
            <p>{project.trusted ? "Git capture is enabled. Saved history stays after revocation." : "Devpulse will not run Git here until you grant trust."}</p>
          </div>
          <button type="button" className="button secondary" disabled={busy}
            onClick={() => {
              capture.reset();
              trust.mutate(!project.trusted);
            }}>
            {changingTrust ? "Waiting…" : project.trusted ? "Revoke trust" : "Trust folder"}
          </button>
        </div>
        <ProjectAgentSharing key={JSON.stringify([project.root_path, project.trusted])}
          project={project} disabled={changingTrust || isChangingFolder || isRemoving} saving={savingSharing} />
        <div className="trust-strip">
          <Icon name="folder" size={18} />
          <div>
            <strong>Remove from Devpulse</strong>
            <p>Deletes this project's saved history, notes and tasks. Your folder is not changed.</p>
          </div>
          <button type="button" className="button secondary" disabled={busy} onClick={onRemove}>
            {isRemoving ? "Waiting…" : "Remove project"}
          </button>
          <ErrorNotice error={removeError} />
        </div>
      </div>
      </div>
    </>
  );
}
