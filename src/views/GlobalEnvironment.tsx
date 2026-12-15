import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { Project } from "../desktop";
import { ErrorNotice } from "../ui";

/**
 * Names of the variables in the Devpulse process environment. They are not
 * project data, but the backend reads them through a project-scoped command,
 * so any registered project can be used to ask.
 */
export function GlobalEnvironment({ project }: { project?: Project }) {
  const inspection = useQuery({
    queryKey: ["environment", project?.id, project?.root_path],
    queryFn: () => desktop.inspectEnvironment(project!.id),
    enabled: Boolean(project),
    staleTime: 30_000,
  });
  const names = inspection.data?.os_names;
  return (
    <section className="panel inventory-panel" aria-labelledby="global-environment">
      <div className="panel-heading">
        <div>
          <p className="eyebrow">System</p>
          <h2 id="global-environment">Global environment</h2>
          <p>Names from the Devpulse process environment. Values are omitted.</p>
        </div>
      </div>
      <ErrorNotice error={inspection.error} />
      {!project ? <p className="section-note">Register a project folder to list the environment names.</p> : null}
      {project && inspection.isPending ? <p className="section-note" role="status">Reading environment names…</p> : null}
      {names?.length ? (
        <ul className="name-list">{names.map((name) => <li key={name}><code>{name}</code></li>)}</ul>
      ) : names ? <p className="section-note">No environment names were reported.</p> : null}
    </section>
  );
}
