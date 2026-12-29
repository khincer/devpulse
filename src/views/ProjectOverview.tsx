import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { Project } from "../desktop";
import { desktop } from "../desktop";
import { displayPath, ErrorNotice, Icon } from "../ui";
import { CopyPath } from "./CopyPath";
import { DeliveryStatus } from "./DeliveryStatus";
import { PlanningSummary } from "./PlanningSummary";
import { ProjectAccessStatus } from "./ProjectAccessStatus";
import { ProjectNotes } from "./ProjectNotes";
import { SnapshotPanel, type SnapshotSelection } from "./SnapshotPanel";
import { StatusPanel } from "./StatusPanel";
import { TerraformCheck } from "./TerraformCheck";
import type { ActionsRunSelection } from "./actionsDiagram";
import { captureMutationKey, usePendingProjectChanges, useProjectTrust } from "./projectAccess";

export const snapshotsKey = (projectId: string) => ["snapshots", projectId] as const;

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
    <div className="overview">
      <header className="page-heading">
        <div className="heading-text">
          <h1>{project.name}</h1>
          <CopyPath path={displayPath(project.root_path)} />
        </div>
        <button type="button" className="button secondary" onClick={onOpenSettings}>
          <Icon name="settings" size={17} />Project settings
        </button>
      </header>

      <div className="overview-layout">
        <StatusPanel trusted={project.trusted} history={history} action={project.trusted ? (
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
        )}>
          <ErrorNotice error={trust.error ?? capture.error} />
          {capture.isSuccess ? <p className="save-status" role="status">Snapshot saved.</p> : null}
        </StatusPanel>
        {/* Follows the status panel here so reading and focus order match the stacked layout. */}
        <div className="overview-rail">
          <PlanningSummary projectId={project.id} onOpenPlan={onOpenPlan} onAddTask={onAddTask} />
          <DeliveryStatus key={JSON.stringify([project.root_path, project.trusted])} project={project} onOpenRun={onOpenRun} />
          <TerraformCheck project={project} />
          <ProjectAccessStatus project={project} onManage={onOpenSettings} />
        </div>
        <SnapshotPanel projectId={project.id} trusted={project.trusted} history={history}
          selection={selection} onSelect={setSelection} />
        <ProjectNotes projectId={project.id} getProjectNote={desktop.getProjectNote} saveProjectNote={desktop.saveProjectNote} />
      </div>
    </div>
  );
}
