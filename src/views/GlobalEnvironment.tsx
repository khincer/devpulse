import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { Project } from "../desktop";
import { ErrorNotice, Icon } from "../ui";
import "./EnvironmentView.css";

/**
 * Names of the variables in the Devpulse process environment. They are not
 * project data, but the backend reads them through a project-scoped command,
 * so any registered project can be used to ask.
 */
export function GlobalEnvironment({ project }: { project?: Project }) {
  const [query, setQuery] = useState("");
  const inspection = useQuery({
    queryKey: ["environment", project?.id, project?.root_path],
    queryFn: () => desktop.inspectEnvironment(project!.id),
    enabled: Boolean(project),
    staleTime: 30_000,
  });
  const names = inspection.data?.os_names;
  const needle = query.trim().toLowerCase();
  const shown = names?.filter((name) => name.toLowerCase().includes(needle));
  return (
    <section className="panel" aria-labelledby="global-environment">
      <div className="panel-heading">
        <div>
          <h2 id="global-environment">Global environment</h2>
          <p>Names from the Devpulse process environment. Values are omitted.</p>
        </div>
        {names?.length ? <span className="env-pill">{names.length} {names.length === 1 ? "name" : "names"}</span> : null}
      </div>
      {inspection.isError ? <div className="request-error"><ErrorNotice error={inspection.error} /></div> : null}
      {!project ? <p className="section-note">Register a project folder to list the environment names.</p> : null}
      {project && inspection.isPending ? <p className="section-note" role="status">Reading environment names…</p> : null}
      {names?.length ? (
        <>
          <div className="env-toolbar">
            <label className="env-search">
              <Icon name="search" size={16} />
              <input type="search" placeholder="Search names" aria-label="Search names" value={query}
                onChange={(event) => setQuery(event.target.value)} />
            </label>
          </div>
          {shown?.length
            ? <ul className="name-list">{shown.map((name) => <li key={name}><code>{name}</code></li>)}</ul>
            : <p className="section-note">No names match.</p>}
        </>
      ) : names ? <p className="section-note">No environment names were reported.</p> : null}
    </section>
  );
}
