import { useQuery } from "@tanstack/react-query";
import { desktop } from "./desktop";
import type { CliToolStatus, Project } from "./desktop";
import { ErrorNotice, Icon } from "./ui";

export function ProjectEnvironment({ project }: { project: Project }) {
  const inspection = useQuery({
    queryKey: ["environment", project.id],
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
          <section className="panel inventory-panel" aria-labelledby="env-file-heading">
            <div className="panel-heading">
              <div>
                <h2 id="env-file-heading">Project .env files</h2>
                <p>Values are never displayed. Only keys and whether they are set are shown.</p>
              </div>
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
          </section>
          <section className="panel inventory-panel" aria-labelledby="os-env-heading">
            <div className="panel-heading">
              <div>
                <h2 id="os-env-heading">OS environment names</h2>
                <p>Names from the Devpulse process environment. Values are omitted.</p>
              </div>
            </div>
            {inspection.data.os_names.length ? (
              <ul className="name-list">{inspection.data.os_names.map((name) => <li key={name}><code>{name}</code></li>)}</ul>
            ) : <p className="section-note">No environment names were reported.</p>}
          </section>
        </div>
      )}
    </>
  );
}

function formatProbeState(state: CliToolStatus["auth_state"]): string {
  if (state === "available") return "Available";
  if (state === "unavailable") return "Unavailable";
  if (state === "not_checked") return "Not checked";
  return "Check failed";
}

export function Toolchain() {
  const tools = useQuery({
    queryKey: ["toolchain"],
    queryFn: desktop.listToolchain,
    staleTime: 60_000,
  });
  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <p className="eyebrow">Local system</p>
          <h1>Toolchain</h1>
          <p>Inspect command-line tools resolved from Windows PATH.</p>
        </div>
        <button type="button" className="button secondary" disabled={tools.isFetching} onClick={() => void tools.refetch()}>
          <Icon name="refresh" size={16} /> Probe tools
        </button>
      </header>
      <ErrorNotice error={tools.error} />
      {tools.isPending ? <p className="section-note" role="status">Probing local tools…</p> : null}
      {tools.data && (
        <section className="panel inventory-panel" aria-labelledby="tools-heading">
          <div className="panel-heading">
            <div>
              <h2 id="tools-heading">CLI inventory</h2>
              <p>Authentication remains unchecked when no safe local probe is available.</p>
            </div>
          </div>
          {tools.data.length ? (
            <div className="table-scroll" tabIndex={0} role="region" aria-label="CLI inventory table">
              <table className="tools">
                <thead>
                  <tr><th scope="col">Tool</th><th scope="col">Version</th><th scope="col">Authentication</th></tr>
                </thead>
                <tbody>
                  {tools.data.map((tool) => (
                    <tr key={tool.name}>
                      <th scope="row">
                        <strong>{tool.name}</strong>
                        <code>{tool.path ?? "Not found on PATH"}</code>
                      </th>
                      <td>{tool.version ?? formatProbeState(tool.version_state)}</td>
                      <td>{formatProbeState(tool.auth_state)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : <p className="section-note">No tools were reported.</p>}
        </section>
      )}
    </>
  );
}
