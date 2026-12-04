import type { desktop } from "../desktop";

export type ActionsRunSelection = { projectId: string; runId: string; attempt: number };
export type ActionsRunDetail = Awaited<ReturnType<typeof desktop.getActionsRunDetail>>;
type ObservedJob = ActionsRunDetail["jobs"][number];

export const orderedSteps = (job: ObservedJob) => [...job.steps].sort((left, right) => left.number - right.number);
export const isActive = (status: string) => status === "in_progress";

export function buildActionsDiagram(detail: ActionsRunDetail): string {
  const lines = ["flowchart TB"];
  detail.jobs.forEach((job, jobIndex) => {
    const jobId = `j${jobIndex}`;
    const steps = orderedSteps(job);
    if (!steps.length) {
      lines.push(`${jobId}["Job ${jobIndex + 1}"]`);
      return;
    }
    lines.push(`subgraph ${jobId}["Job ${jobIndex + 1}"]`);
    steps.forEach((step, stepIndex) => {
      const stepId = `${jobId}s${stepIndex}`;
      lines.push(`${stepId}["Step ${jobIndex + 1}.${stepIndex + 1}"]`);
      if (stepIndex > 0) lines.push(`${jobId}s${stepIndex - 1} --> ${stepId}`);
      if (isActive(step.status)) lines.push(`class ${stepId} active`);
    });
    lines.push("end");
  });
  return lines.join("\n");
}
