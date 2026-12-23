import { useId } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop, type Project } from "../desktop";
import { ErrorNotice } from "../ui";

export const agentSharingKey = (projectId: string, rootPath: string) =>
  ["project-agent-sharing", projectId, rootPath] as const;
export const agentSharingMutationKey = (projectId: string) =>
  ["set-project-agent-sharing", projectId] as const;

export function useAgentSharing(project: Project) {
  return useQuery({
    queryKey: agentSharingKey(project.id, project.root_path),
    queryFn: () => desktop.getProjectAgentSharing(project.id),
    enabled: project.trusted,
  });
}

export function ProjectAgentSharing({ project, disabled, saving }: {
  project: Project;
  disabled: boolean;
  saving: boolean;
}) {
  const client = useQueryClient();
  const headingId = useId();
  const descriptionId = useId();
  const queryKey = agentSharingKey(project.id, project.root_path);
  const sharing = useAgentSharing(project);
  const update = useMutation({
    mutationKey: agentSharingMutationKey(project.id),
    mutationFn: (shared: boolean) => desktop.setProjectAgentSharing(project.id, shared),
    onSuccess: async (shared) => {
      await client.cancelQueries({ queryKey, exact: true });
      client.setQueryData(queryKey, shared);
    },
  });

  return (
    <section className="panel" aria-labelledby={headingId}>
      <div className="panel-heading">
        <div>
          <h2 id={headingId}>Agent sharing</h2>
          <p id={descriptionId}>
            When a connected agent asks, this project's name, ID, and latest Git, monitor, and Terraform
            summaries can leave this PC. Only Git and monitor observations saved after sharing is enabled are
            included. Turning sharing off blocks future reads but cannot retract past responses.
            {!project.trusted ? " Trust this folder before sharing its status." : null}
          </p>
        </div>
        <label>
          <input
            type="checkbox"
            aria-describedby={descriptionId}
            checked={project.trusted && sharing.data === true}
            disabled={!project.trusted || disabled || saving || sharing.data === undefined}
            onChange={(event) => update.mutate(event.target.checked)}
          />
          {" "}Share status with agents
        </label>
        {project.trusted && sharing.isError ? (
          <button className="button secondary" type="button" disabled={disabled || saving || sharing.isFetching}
            onClick={() => void sharing.refetch()}>
            Retry sharing settings
          </button>
        ) : null}
        {project.trusted && sharing.isPending ? <p role="status">Loading sharing settings…</p> : null}
        {saving ? <p role="status">Saving sharing settings…</p> : null}
        <ErrorNotice error={project.trusted ? update.error ?? sharing.error : null} />
      </div>
    </section>
  );
}
