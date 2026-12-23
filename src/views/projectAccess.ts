import { useIsMutating, useMutation, useQueryClient } from "@tanstack/react-query";
import type { Project } from "../desktop";
import { desktop } from "../desktop";
import { agentSharingKey, agentSharingMutationKey } from "./ProjectAgentSharing";
import { terraformCheckKey } from "./TerraformCheck";

export const projectsKey = ["projects"] as const;
export const captureMutationKey = (projectId: string) => ["capture-snapshot", projectId] as const;
const trustMutationKey = (projectId: string) => ["set-project-trust", projectId] as const;

export function useProjectTrust(project: Project) {
  const client = useQueryClient();
  return useMutation({
    mutationKey: trustMutationKey(project.id),
    mutationFn: (trusted: boolean) => desktop.setProjectTrust(project.id, trusted),
    onSuccess: async (next) => {
      const checkFilter = { queryKey: terraformCheckKey(next.id, next.root_path), exact: true };
      const sharingFilter = { queryKey: agentSharingKey(next.id, next.root_path), exact: true };
      if (!next.trusted) await Promise.all([client.cancelQueries(checkFilter), client.cancelQueries(sharingFilter)]);
      client.setQueryData<Project[]>(projectsKey, (projects) =>
        projects?.map((item) => item.id === next.id && item.root_path === next.root_path ? next : item),
      );
      if (!next.trusted) {
        client.setQueryData(checkFilter.queryKey, null);
        client.removeQueries(sharingFilter);
      }
    },
  });
}

/** Project changes in flight, including ones started from another view. */
export function usePendingProjectChanges(projectId: string) {
  return {
    capturing: useIsMutating({ mutationKey: captureMutationKey(projectId), exact: true }) > 0,
    changingTrust: useIsMutating({ mutationKey: trustMutationKey(projectId), exact: true }) > 0,
    savingSharing: useIsMutating({ mutationKey: agentSharingMutationKey(projectId), exact: true }) > 0,
  };
}
