import { useEffect, useId, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop, type Project, type TerraformCheckSummary } from "../desktop";

export const terraformCheckKey = (projectId: string, rootPath: string) =>
  ["terraform-check", projectId, rootPath] as const;

const checkLabels = {
  configuration_read: "Configuration read",
  warnings: "Configuration warnings",
  no_root_configuration: "No root configuration",
  unavailable: "Check unavailable",
} satisfies Record<TerraformCheckSummary["status"], string>;

const checkTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

function TrustedCheck({ projectId, rootPath }: { projectId: string; rootPath: string }) {
  const client = useQueryClient();
  const [ready, setReady] = useState(false);
  useEffect(() => {
    let stopped = false;
    let dispose: (() => void) | undefined;
    const filter = { queryKey: terraformCheckKey(projectId, rootPath), exact: true };
    void desktop.onTerraformCheckChanged((changedId) => {
      if (stopped || changedId !== projectId) return;
      // An initial read may have started before the scheduler published the result.
      void client.cancelQueries(filter).then(() => {
        if (!stopped) return client.invalidateQueries(filter);
      });
    }).then((unlisten) => {
      if (stopped) unlisten();
      else {
        dispose = unlisten;
        setReady(true);
      }
    }, () => {
      if (!stopped) setReady(true);
    });
    return () => {
      stopped = true;
      dispose?.();
    };
  }, [client, projectId, rootPath]);

  const check = useQuery({
    queryKey: terraformCheckKey(projectId, rootPath),
    queryFn: () => desktop.getTerraformCheck(projectId),
    enabled: ready,
    // Overview may have missed events while another view was open.
    staleTime: 0,
  });
  const result = check.data;
  return (
    <p role="status">
      {check.isError ? "Check unavailable" : result ? (
        <>
          <strong>{checkLabels[result.status]}</strong>
          {" · Checked "}
          <time dateTime={result.checked_at}>{checkTime.format(new Date(result.checked_at))}</time>
        </>
      ) : "Waiting for the first check."}
    </p>
  );
}

export function TerraformCheck({ project }: { project: Project }) {
  const headingId = useId();
  return (
    <section className="panel" aria-labelledby={headingId}>
      <div className="panel-heading"><h2 id={headingId}>Terraform check</h2></div>
      <div className="panel-body">
        {project.trusted
          ? <TrustedCheck key={project.root_path} projectId={project.id} rootPath={project.root_path} />
          : <p>Trust this folder to enable background checks.</p>}
      </div>
    </section>
  );
}
