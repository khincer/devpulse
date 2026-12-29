import { useEffect, useId, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop, type Project, type TerraformCheckSummary } from "../desktop";

export const terraformCheckKey = (projectId: string, rootPath: string) =>
  ["terraform-check", projectId, rootPath] as const;

const nestedDirectories = (count: number) =>
  `${count} nested configuration ${count === 1 ? "directory" : "directories"}`;

function describeCheck({ status, nested_configurations: nested, scan_incomplete: incomplete }: TerraformCheckSummary) {
  const unread = "Scan incomplete. Some folders were not read, so more configuration may exist.";
  switch (status) {
    case "unavailable":
      return { label: "Check unavailable", details: [] };
    case "no_root_configuration":
      if (nested > 0) {
        return {
          label: `${nestedDirectories(nested)} found`,
          details: ["Detection does not mean a directory is initialized or deployed.", ...(incomplete ? [unread] : [])],
        };
      }
      return incomplete
        ? { label: "Scan incomplete", details: ["Some folders were not read, so configuration may still exist."] }
        : { label: "No Terraform configuration found", details: [] };
    default:
      return {
        label: status === "warnings" ? "Root configuration has warnings" : "Root configuration read",
        details: [
          ...(nested > 0 ? [`${nestedDirectories(nested)} also found.`] : []),
          ...(incomplete ? [unread] : []),
        ],
      };
  }
}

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
  const description = result ? describeCheck(result) : undefined;
  return (
    <>
      <p role="status">
        {check.isError ? "Check unavailable" : result && description ? (
          <>
            <strong>{description.label}</strong>
            {" · Checked "}
            <time dateTime={result.checked_at}>{checkTime.format(new Date(result.checked_at))}</time>
          </>
        ) : "Waiting for the first check."}
      </p>
      {check.isError ? null : description?.details.map((detail) => <p key={detail}>{detail}</p>)}
    </>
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
