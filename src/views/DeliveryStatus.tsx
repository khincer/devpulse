import { useEffect, useId, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { Project } from "../desktop";
import { asError, errorCode } from "../desktopError";
import { Icon } from "../ui";
import { activityPollInterval, useActivityVisibility } from "./activityVisibility";
import type { ActionsRunSelection } from "./actionsDiagram";

const checkedTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
type ActivityStatus = Awaited<ReturnType<typeof desktop.getProjectActivity>>["status"];
type ObservedStatus = Exclude<ActivityStatus, { kind: "unavailable" }>;
/** Failures are kept as data so a background retry does not blank the reason. */
type ActivityReport = { lastSuccessfulAt: string | undefined } & (
  | { status: ObservedStatus; failure?: undefined }
  | { status?: undefined; failure: Error }
);

/** Identifies a delivery state. Step progress within one run is not a new state. */
function signature(status: ObservedStatus): string {
  if (status.kind === "idle") return status.kind;
  return JSON.stringify([
    status.kind, status.run.run_id, status.run.attempt, status.kind === "deploying" ? status.target : null,
  ]);
}

function useStateChangeHighlight(observed: string | undefined) {
  const previous = useRef<string | undefined>(undefined);
  const [highlighted, setHighlighted] = useState(false);
  useEffect(() => {
    if (observed === undefined) return;
    if (previous.current !== undefined && previous.current !== observed) setHighlighted(true);
    previous.current = observed;
  }, [observed]);
  return { highlighted, clear: () => setHighlighted(false) };
}

export function DeliveryStatus({ project, onOpenRun }: {
  project: Project;
  onOpenRun: (selection: ActionsRunSelection) => void;
}) {
  const headingId = useId();
  const visible = useActivityVisibility();
  const client = useQueryClient();
  const queryKey = ["project-activity", project.id, project.root_path] as const;
  const activity = useQuery({
    queryKey,
    queryFn: async (): Promise<ActivityReport> => {
      const failed = (failure: Error): ActivityReport => ({
        failure, lastSuccessfulAt: client.getQueryData<ActivityReport>(queryKey)?.lastSuccessfulAt,
      });
      try {
        const { status, checked_at } = await desktop.getProjectActivity(project.id);
        return status.kind === "unavailable"
          ? failed(new Error("GitHub Actions activity is unavailable."))
          : { status, lastSuccessfulAt: checked_at };
      } catch (error) {
        return failed(asError(error, "GitHub Actions activity is unavailable."));
      }
    },
    enabled: project.trusted && visible,
    refetchInterval: visible ? activityPollInterval : false,
    refetchOnWindowFocus: false,
    retry: false,
  });
  const report = project.trusted && visible && activity.isFetchedAfterMount ? activity.data : undefined;
  const { highlighted, clear } = useStateChangeHighlight(report?.status && signature(report.status));
  const failure = report?.failure;
  const notConfigured = errorCode(failure) === "activity_not_configured";

  function content() {
    if (!project.trusted) return <p>Trust this folder to check delivery activity.</p>;
    if (failure && notConfigured) {
      return (
        <div>
          <strong>Not configured</strong>
          <p>Add <code>.devpulse/activity.json</code> and a GitHub.com <code>origin</code> remote to see CI and deployments here.</p>
        </div>
      );
    }
    if (failure) {
      const lastCheck = report.lastSuccessfulAt;
      return (
        <div>
          <strong className="warning-text">Couldn't load</strong>
          <p>{failure.message}</p>
          {lastCheck ? (
            <p>Last successful check <time dateTime={lastCheck}>{checkedTime.format(new Date(lastCheck))}</time> (stale)</p>
          ) : null}
        </div>
      );
    }
    const status = report?.status;
    if (!status || (status.kind === "idle" && activity.isFetching)) {
      return <><Icon name="pulse" /><span>Checking delivery activity…</span></>;
    }
    if (status.kind === "idle") return <><Icon name="pulse" /><span>Idle</span></>;
    const label = status.kind === "pr_ci" ? "PR CI running" : status.kind === "deployment_ci" ? "Deployment CI running" : "Deploying";
    const { run } = status;
    return (
      <button type="button" className="button secondary" onClick={() => onOpenRun({
        projectId: project.id, runId: run.run_id, attempt: run.attempt,
      })}>
        <Icon name={status.kind === "deploying" ? "deployment" : "pulse"} />
        <span>{label}
          {status.kind === "deploying" && <> · {status.target ?? "Target unavailable"} · {status.step ?? "Step unavailable"}</>}
          <small>{run.workflow_name}{status.kind === "pr_ci" && run.pr_number !== null ? ` · PR #${run.pr_number}` : ""}</small>
        </span>
      </button>
    );
  }

  return (
    <section className={highlighted ? "panel delivery-changed" : "panel"} aria-labelledby={headingId}
      onAnimationEnd={clear}>
      <div className="panel-heading"><h2 id={headingId}>Delivery activity</h2></div>
      <div className="panel-body">
        <div className="delivery-state" role="status">{content()}</div>
        {failure && !notConfigured ? (
          <button type="button" className="button secondary" disabled={activity.isFetching}
            onClick={() => void activity.refetch()}>Retry delivery check</button>
        ) : null}
      </div>
    </section>
  );
}
