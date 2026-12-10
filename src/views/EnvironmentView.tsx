import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { Project } from "../desktop";
import { ErrorNotice, Icon } from "../ui";
import "./EnvironmentView.css";

export function EnvironmentView({ project }: { project: Project }) {
  const inspection = useQuery({
    queryKey: ["environment", project.id, project.root_path],
    queryFn: () => desktop.inspectEnvironment(project.id),
    staleTime: 30_000,
  });
  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <p className="eyebrow">Project workspace</p>
          <h1>Environment</h1>
          <p className="path">{project.name} / Configuration keys</p>
        </div>
        <button type="button" className="button secondary" disabled={inspection.isFetching} onClick={() => void inspection.refetch()}>
          <Icon name="refresh" size={16} /> Rescan keys
        </button>
      </header>
      <ErrorNotice error={inspection.error} />
      {inspection.isPending ? <p className="section-note" role="status">Scanning environment keys…</p> : null}
      {inspection.data && (
        <div className="details-panels">
          <details className="panel inventory-panel environment-disclosure" open>
            <summary className="panel-heading">
              <h2>Project .env files</h2>
            </summary>
            <div className="panel-heading environment-description">
              <p>Values are never displayed. Only keys and whether they are set are shown.</p>
            </div>
            {inspection.data.files.length ? inspection.data.files.map((file) => (
              <section className="inventory-group" key={file.name} aria-label={file.name}>
                <h3><Icon name="environment" size={16} /><code>{file.name}</code></h3>
                {file.entries.length ? (
                  <dl className="inventory-list">
                    {file.entries.map((entry) => (
                      <div key={entry.name}>
                        <dt><code>{entry.name}</code></dt>
                        <dd>{entry.has_value ? "Set" : "Empty"}</dd>
                      </div>
                    ))}
                  </dl>
                ) : <p className="section-note">No recognized keys.</p>}
              </section>
            )) : <p className="section-note">No readable .env files found in the project root.</p>}
          </details>
          <details className="panel inventory-panel environment-disclosure" open>
            <summary className="panel-heading">
              <h2>OS environment names</h2>
            </summary>
            <div className="panel-heading environment-description">
              <p>Names from the Devpulse process environment. Values are omitted.</p>
            </div>
            {inspection.data.os_names.length ? (
              <ul className="name-list">{inspection.data.os_names.map((name) => <li key={name}><code>{name}</code></li>)}</ul>
            ) : <p className="section-note">No environment names were reported.</p>}
          </details>
        </div>
      )}
    </>
  );
}
