import { useQuery } from "@tanstack/react-query";
import type { TerraformModules } from "../desktop";

type TerraformProject = { id: string; root_path: string; trusted: boolean };

export const terraformModulesKey = (project: TerraformProject) =>
  ["terraform-modules", project.id, project.root_path] as const;
export const terraformTargetKey = (project: TerraformProject) =>
  ["terraform-target", project.id, project.root_path] as const;

/** Directories are project-relative, and the empty path is the project root. */
export const directoryName = (directory: string) => directory || "Project root";

/** Shared by the preview directory and the module browser, so one scan serves both. */
export function useTerraformModules(
  project: TerraformProject, discover: (projectId: string) => Promise<TerraformModules>,
) {
  return useQuery({
    queryKey: terraformModulesKey(project),
    queryFn: () => discover(project.id),
    enabled: project.trusted,
    retry: false,
    refetchOnMount: "always",
  });
}
