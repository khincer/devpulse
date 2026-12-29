import { useEffect, useId, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import { ErrorNotice, Icon } from "../ui";
import { activityPollInterval, useActivityVisibility } from "./activityVisibility";
import { buildActionsDiagram, isActive, orderedSteps } from "./actionsDiagram";
import type { ActionsRunDetail as RunDetail, ActionsRunSelection } from "./actionsDiagram";

const statusText = (status: string) => status.replaceAll("_", " ");

function ActionsDiagram({ detail }: { detail: RunDetail }) {
  const diagramId = `actions-${useId().replace(/[^a-z0-9-]/gi, "")}`;
  const result = useRef<HTMLDivElement>(null);
  const [failed, setFailed] = useState(false);
  const source = buildActionsDiagram(detail);
  const nodeCount = detail.jobs.reduce((total, job) => total + 1 + job.steps.length, 0);

  useEffect(() => {
    let discarded = false;
    if (nodeCount > 100) return;
    void import("mermaid").then(async ({ default: mermaid }) => {
      if (discarded) return;
      mermaid.initialize({ startOnLoad: false, securityLevel: "strict", htmlLabels: false, suppressErrorRendering: true });
      const { svg } = await mermaid.render(diagramId, source);
      if (discarded || !result.current) return;
      const image = new DOMParser().parseFromString(svg, "image/svg+xml").documentElement;
      if (image.localName !== "svg" || image.namespaceURI !== "http://www.w3.org/2000/svg") throw new Error("Invalid diagram");
      image.querySelectorAll("style").forEach((element) => element.remove());
      image.querySelectorAll("[style]").forEach((element) => element.removeAttribute("style"));
      image.removeAttribute("style");
      // Mermaid sizes the drawing with the inline style removed above; without it the drawing fills the panel.
      const naturalWidth = Number(image.getAttribute("viewBox")?.trim().split(/[\s,]+/)[2]);
      if (Number.isFinite(naturalWidth) && naturalWidth > 0) image.setAttribute("width", String(naturalWidth));
      result.current.replaceChildren(document.importNode(image, true));
      setFailed(false);
    }).catch(() => {
      if (discarded) return;
      result.current?.replaceChildren();
      setFailed(true);
    });
    return () => { discarded = true; };
  }, [diagramId, source, nodeCount]);

  return <>
    {(nodeCount > 100 || failed) && <p className="section-note">Diagram unavailable. The job and step list is still available.</p>}
    <div className="actions-diagram" aria-hidden="true" hidden={nodeCount > 100 || failed} ref={result} />
  </>;
}

export function ActionsRunDetail({ selection, trusted, onDismiss }: {
  selection: ActionsRunSelection;
  trusted: boolean;
  onDismiss: () => void;
}) {
  const visible = useActivityVisibility();
  const title = useRef<HTMLHeadingElement>(null);
  const headingId = useId();
  const { projectId, runId, attempt } = selection;
  const run = useQuery({
    queryKey: ["actions-run", projectId, runId, attempt],
    queryFn: () => desktop.getActionsRunDetail(projectId, runId, attempt),
    enabled: trusted && visible,
    refetchInterval: visible ? activityPollInterval : false,
    refetchOnWindowFocus: false,
    retry: false,
  });
  useEffect(() => { title.current?.focus(); }, []);
  return (
    <section className="panel actions-run" aria-labelledby={headingId}>
      <div className="panel-heading">
        <div>
          <p className="eyebrow">Run {runId} · Attempt {attempt}</p>
          <h2 id={headingId} ref={title} tabIndex={-1}>GitHub Actions run</h2>
          {trusted && run.data && <p>{run.data.run.workflow_name}</p>}
        </div>
        <button type="button" className="button secondary" onClick={onDismiss}>Close run details</button>
      </div>
      {!trusted && <p className="section-note">Trust the project folder to view this run.</p>}
      {trusted && run.isPending && <p className="section-note" role="status">Loading jobs and steps…</p>}
      {trusted && <ErrorNotice error={run.error} />}
      {trusted && run.isError && run.data && <p className="section-note">Showing last known jobs and steps.</p>}
      {trusted && run.data && (run.data.jobs.length ? <>
        <ActionsDiagram detail={run.data} />
        <ol className="actions-job-list" aria-label="Jobs and steps">
          {run.data.jobs.map((job, jobIndex) => (
            <li key={jobIndex}>
              <h3><span>Job {jobIndex + 1}:</span> {job.name}</h3>
              <p>{statusText(job.status)}</p>
              {job.steps.length ? (
                <ol>
                  {orderedSteps(job).map((step, stepIndex) => (
                    <li key={stepIndex} data-active={isActive(step.status) || undefined}>
                      <span>Step {jobIndex + 1}.{stepIndex + 1}</span>
                      <strong>{step.name}</strong>
                      <span>{isActive(step.status) && <Icon name="pulse" size={15} />}{statusText(step.status)}</span>
                    </li>
                  ))}
                </ol>
              ) : <p className="section-note">No steps reported.</p>}
            </li>
          ))}
        </ol>
      </> : <p className="section-note">No jobs reported yet.</p>)}
    </section>
  );
}
