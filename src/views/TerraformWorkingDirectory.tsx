import { useId } from "react";
import { useMutation, useQueryClient, type UseQueryResult } from "@tanstack/react-query";
import { desktop, type Project, type TerraformPreviewTarget } from "../desktop";
import { ErrorNotice } from "../ui";
import { directoryName, terraformTargetKey, useTerraformModules } from "./terraformDirectories";

/** Chooses where previews run. Browsing modules elsewhere on the page never changes it. */
export function TerraformWorkingDirectory({ project, target, disabled }: {
  project: Project;
  target: UseQueryResult<TerraformPreviewTarget>;
  disabled: boolean;
}) {
  const id = useId();
  const client = useQueryClient();
  const modules = useTerraformModules(project, desktop.listTerraformModules);
  const filter = { queryKey: terraformTargetKey(project), exact: true };
  const selection = useMutation({
    mutationFn: (directory: string) => desktop.selectTerraformDirectory(project.id, directory),
    onSuccess: async (next) => {
      await client.cancelQueries(filter);
      client.setQueryData(filter.queryKey, next);
    },
    onError: () => client.invalidateQueries(filter),
  });
  const current = target.data?.directory ?? null;
  const available = target.data?.available ?? false;
  const discovered = modules.data?.directories ?? [];
  const options = current === null || discovered.includes(current) ? discovered : [current, ...discovered];

  return (
    <section className="panel" aria-labelledby={`${id}-heading`}>
      <div className="panel-heading"><h2 id={`${id}-heading`}>Preview directory</h2></div>
      <div className="panel-body">
        {target.isPending ? <p role="status">Checking the preview directory…</p> : null}
        {target.isSuccess && options.length > 0 ? (
          <div className="terraform-directory-field">
            <label htmlFor={`${id}-directory`}>Working directory</label>
            {/* The empty path is the project root, so option values carry a prefix. */}
            <select id={`${id}-directory`} aria-describedby={`${id}-help`} disabled={disabled || selection.isPending}
              value={current === null ? "" : `/${current}`}
              onChange={(event) => selection.mutate(event.target.value.slice(1))}>
              {current === null ? <option value="" disabled>Choose a directory</option> : null}
              {options.map((directory) => (
                <option key={directory} value={`/${directory}`}>
                  {directoryName(directory)}{directory === current && !available ? " (unavailable)" : ""}
                </option>
              ))}
            </select>
          </div>
        ) : null}
        {target.isSuccess && options.length === 0 && modules.isSuccess ? (
          <p>{modules.data.incomplete
            ? "The scan is incomplete and has not found a directory to preview."
            : "There is no Terraform configuration to preview."}</p>
        ) : null}
        {current !== null && !available ? (
          <p className="notice" role="status">
            {directoryName(current)} is missing, no longer holds Terraform configuration, or has a path too long
            to run Terraform in. Choose another directory to preview changes.
          </p>
        ) : null}
        <p id={`${id}-help`}>
          Previews run only in this directory. The list can include reusable modules, so choose one you have
          initialized. Browsing modules below does not change it.
        </p>
        <ErrorNotice error={target.error ?? selection.error} />
      </div>
    </section>
  );
}
