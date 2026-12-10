import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { Project } from "../desktop";
import { Icon } from "../ui";
import { activityPollInterval, useActivityVisibility } from "./activityVisibility";
import type { ActionsRunSelection } from "./actionsDiagram";

const checkedTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
type ActivityReport = {
  status: Awaited<ReturnType<typeof desktop.getProjectActivity>>["status"];
  lastSuccessfulAt: string | undefined;
};

export function DeliveryStatus({ project, onOpenRun }: {
  project: Project;
  onOpenRun: (selection: ActionsRunSelection) => void;
}) {
  const visible = useActivityVisibility();
  const client = useQueryClient();
  const queryKey = ["project-activity", project.id, project.root_path] as const;
  const activity = useQuery({
    queryKey,
    queryFn: async (): Promise<ActivityReport> => {
      const { status, checked_at } = await desktop.getProjectActivity(project.id);
      return {
        status,
        lastSuccessfulAt: status.kind === "unavailable"
          ? client.getQueryData<ActivityReport>(queryKey)?.lastSuccessfulAt : checked_at,
      };
    },
    enabled: project.trusted && visible,
    refetchInterval: visible ? activityPollInterval : false,
    refetchOnWindowFocus: false,
    retry: false,
  });
  const status = activity.data?.status;
  const unavailable = !project.trusted || activity.isError || status?.kind === "unavailable";
  if (!visible || unavailable || !status || !activity.isFetchedAfterMount || (status.kind === "idle" && activity.isFetching)) {
    const lastCheck = project.trusted ? activity.data?.lastSuccessfulAt : undefined;
    return (
      <p className="delivery-state" role="status">
        <Icon name="pulse" />
        <span>{unavailable ? "Delivery activity unavailable" : "Checking delivery activity…"}
          {unavailable && lastCheck && <> · Last successful check <time dateTime={lastCheck}>
            {checkedTime.format(new Date(lastCheck))}
          </time> (stale)</>}
        </span>
      </p>
    );
  }
  if (status.kind === "idle") {
    return <p className="delivery-state" role="status"><Icon name="pulse" /><span>Idle</span></p>;
  }
  const label = status.kind === "pr_ci" ? "PR CI running" : status.kind === "deployment_ci" ? "Deployment CI running" : "Deploying";
  const { run } = status;
  return (
    <div className="delivery-state" role="status">
      <button type="button" className="button secondary" onClick={() => onOpenRun({
        projectId: project.id, runId: run.run_id, attempt: run.attempt,
      })}>
        <Icon name={status.kind === "deploying" ? "deployment" : "pulse"} />
        <span>{label}
          {status.kind === "deploying" && <> · {status.target ?? "Target unavailable"} · {status.step ?? "Step unavailable"}</>}
          <small>{run.workflow_name}{status.kind === "pr_ci" && run.pr_number !== null ? ` · PR #${run.pr_number}` : ""}</small>
        </span>
      </button>
    </div>
  );
}
