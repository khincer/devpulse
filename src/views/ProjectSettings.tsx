import { useEffect, useRef } from "react";
import type { Project } from "../desktop";
import { displayPath, ErrorNotice } from "../ui";
import { CopyPath } from "./CopyPath";
import { ProjectAgentSharing } from "./ProjectAgentSharing";
import { usePendingProjectChanges, useProjectTrust } from "./projectAccess";

export function ProjectSettings({
  project, onBack, onChangeFolder, isChangingFolder, folderChangeError, onRemove, isRemoving, removeError,
}: {
  project: Project;
  onBack: () => void;
  onChangeFolder: () => void;
  isChangingFolder: boolean;
  folderChangeError: Error | null;
  onRemove: () => void;
  isRemoving: boolean;
  removeError: Error | null;
}) {
  const title = useRef<HTMLHeadingElement>(null);
  const trust = useProjectTrust(project);
  const { capturing, changingTrust, savingSharing } = usePendingProjectChanges(project.id);
  const busy = capturing || changingTrust || savingSharing || isChangingFolder || isRemoving;

  useEffect(() => { title.current?.focus(); }, []);

  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <h1 ref={title} tabIndex={-1}>Project settings</h1>
          <p>{project.name}</p>
        </div>
        <button type="button" className="button secondary" onClick={onBack}>Back to Overview</button>
      </header>
      <div className="panel">
        <section className="setting" aria-labelledby="project-folder-heading">
          <h2 id="project-folder-heading">Project folder</h2>
          <div className="setting-body">
            <CopyPath path={displayPath(project.root_path)} />
            <p>Changing the folder keeps saved notes and history. The new folder needs to be trusted separately.</p>
            <button type="button" className="button secondary compact" disabled={busy} onClick={() => {
              trust.reset();
              onChangeFolder();
            }}>
              {isChangingFolder ? "Changing folder…" : "Change folder"}
            </button>
            <ErrorNotice error={folderChangeError} />
          </div>
        </section>

        <section className="setting" aria-labelledby="folder-trust-heading">
          <h2 id="folder-trust-heading">Folder trust</h2>
          <div className="setting-body">
            <div role="status">
              <p className="setting-state">{project.trusted ? "Trusted folder" : "Folder not trusted"}</p>
              <p>{project.trusted
                ? "Git capture is enabled. Saved history stays after revocation."
                : "Devpulse will not run Git here until you grant trust."}</p>
            </div>
            <button type="button" className="button secondary compact" disabled={busy}
              onClick={() => trust.mutate(!project.trusted)}>
              {changingTrust ? "Waiting…" : project.trusted ? "Revoke trust" : "Trust folder"}
            </button>
            <ErrorNotice error={trust.error} />
          </div>
        </section>

        <ProjectAgentSharing key={JSON.stringify([project.root_path, project.trusted])}
          project={project} disabled={changingTrust || isChangingFolder || isRemoving} saving={savingSharing} />
      </div>

      <div className="panel danger-panel">
        <section className="setting" aria-labelledby="remove-project-heading">
          <h2 id="remove-project-heading">Remove from Devpulse</h2>
          <div className="setting-body">
            <p>Deletes this project's saved history, notes and tasks. Your folder is not changed.</p>
            <button type="button" className="button danger compact" disabled={busy} onClick={onRemove}>
              {isRemoving ? "Waiting…" : "Remove project"}
            </button>
            <ErrorNotice error={removeError} />
          </div>
        </section>
      </div>
    </>
  );
}
