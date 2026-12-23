import { useState } from "react";
import type { UseQueryResult } from "@tanstack/react-query";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { Project, ProjectSnapshot } from "../desktop";
import { desktop } from "../desktop";
import { displayPath, ErrorNotice, Icon } from "../ui";
import { CopyPath } from "./CopyPath";
import { DeliveryStatus } from "./DeliveryStatus";
import { PlanningSummary } from "./PlanningSummary";
import { ProjectAccessStatus } from "./ProjectAccessStatus";
import { ProjectNotes } from "./ProjectNotes";
import { SnapshotPanel, type SnapshotSelection } from "./SnapshotPanel";
import { TerraformCheck } from "./TerraformCheck";
import type { ActionsRunSelection } from "./actionsDiagram";
import { captureMutationKey, usePendingProjectChanges, useProjectTrust } from "./projectAccess";

export const snapshotsKey = (projectId: string) => ["snapshots", projectId] as const;

const clock = new Intl.DateTimeFormat(undefined, { timeStyle: "short" });
const dateAndClock = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

function capturedTime(value: string) {
  const captured = new Date(value);
  const today = captured.toDateString() === new Date().toDateString();
  return (today ? clock : dateAndClock).format(captured);
}

/** Always the newest snapshot, whichever one the history panel is showing. */
function LatestGitStatus({ history }: { history: UseQueryResult<ProjectSnapshot[]> }) {
  const latest = history.data?.[0];
  if (!latest) {
    return (
      <p className="project-status-note" role="status">
        {history.isPending ? "Loading Git status…"
          : history.isError ? "Git status couldn't be loaded."
          : "No Git status recorded."}
      </p>
    );
  }
  const { git } = latest;
  return (
    <ul className="project-status" aria-label="Latest Git status">
      <li className="project-branch"><Icon name="branch" size={15} />{git.branch ?? "Detached HEAD"}</li>
      {git.staged > 0 ? <li>{git.staged} staged</li> : null}
      <li>{git.unstaged} unstaged</li>
      <li>{git.untracked} untracked</li>
      <li className={git.conflicted > 0 ? "warning-text" : undefined}>{git.conflicted} conflicts</li>
      <li>captured at <time dateTime={latest.captured_at}>{capturedTime(latest.captured_at)}</time></li>
    </ul>
  );
}

export function ProjectOverview({
  project, onOpenRun, onOpenPlan, onAddTask, onOpenSettings, isChangingFolder, isRemoving,
}: {
  project: Project;
  onOpenRun: (selection: ActionsRunSelection) => void;
  onOpenPlan: () => void;
  onAddTask: () => void;
  onOpenSettings: () => void;
  isChangingFolder: boolean;
  isRemoving: boolean;
}) {
  const client = useQueryClient();
  const [selection, setSelection] = useState<SnapshotSelection>({ id: "" });
  const history = useQuery({
    queryKey: snapshotsKey(project.id),
    queryFn: () => desktop.listSnapshots(project.id),
  });
  const trust = useProjectTrust(project);
  const { capturing, changingTrust, savingSharing } = usePendingProjectChanges(project.id);
  const capture = useMutation({
    mutationKey: captureMutationKey(project.id),
    mutationFn: () => desktop.captureSnapshot(project.id),
    onSuccess: async () => {
      setSelection({ id: "" });
      await client.invalidateQueries({ queryKey: snapshotsKey(project.id) });
    },
  });
  const busy = capturing || changingTrust || savingSharing || isChangingFolder || isRemoving;

  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <h1>{project.name}</h1>
          <LatestGitStatus history={history} />
          <CopyPath path={displayPath(project.root_path)} />
        </div>
        <div className="project-heading-actions">
          <button type="button" className="button secondary" onClick={onOpenSettings}>
            <Icon name="settings" size={17} />Project settings
          </button>
          {project.trusted ? (
            <button type="button" className="button primary" disabled={busy} onClick={() => {
              trust.reset();
              capture.mutate();
            }}>
              <Icon name="snapshot" size={17} />
              {capturing ? "Capturing…" : "Capture snapshot"}
            </button>
          ) : (
            <button type="button" className="button primary" disabled={busy} onClick={() => {
              capture.reset();
              trust.mutate(true);
            }}>
              <Icon name="lock" size={17} />
              {changingTrust ? "Waiting…" : "Trust folder"}
            </button>
          )}
        </div>
      </header>

      <ErrorNotice error={trust.error ?? capture.error} />
      {capture.isSuccess ? <p className="save-status" role="status">Snapshot saved.</p> : null}

      <div className="split-layout">
        <div className="split-main">
          <SnapshotPanel projectId={project.id} trusted={project.trusted} history={history}
            selection={selection} onSelect={setSelection} />
          <ProjectNotes projectId={project.id} getProjectNote={desktop.getProjectNote} saveProjectNote={desktop.saveProjectNote} />
        </div>
        <div className="split-rail">
          <PlanningSummary projectId={project.id} onOpenPlan={onOpenPlan} onAddTask={onAddTask} />
          <DeliveryStatus key={JSON.stringify([project.root_path, project.trusted])} project={project} onOpenRun={onOpenRun} />
          <TerraformCheck project={project} />
          <ProjectAccessStatus project={project} onManage={onOpenSettings} />
        </div>
      </div>
    </>
  );
}
