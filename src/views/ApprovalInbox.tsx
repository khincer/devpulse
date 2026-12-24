import { useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { Decision, SessionApproval } from "../desktop";
import { asError } from "../desktopError";
import { ErrorNotice } from "../ui";
import { useFocusReturn } from "./focusReturn";
import { useRetainedKeys } from "./retainedKeys";
import "./CodingSessions.css";

export function ApprovalInbox({ onOpenSession }: {
  onOpenSession: (projectId: string, sessionId: string) => void;
}) {
  const client = useQueryClient();
  const projects = useQuery({ queryKey: ["projects"], queryFn: desktop.listProjects });
  const approvals = useQuery({
    queryKey: ["session-approvals"],
    queryFn: desktop.listSessionApprovals,
    refetchOnWindowFocus: "always",
    staleTime: 0,
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<Error | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const returnFocusTo = useFocusReturn(busy, heading);
  const keys = useRetainedKeys();

  async function reply(item: SessionApproval, decision: Decision, control: HTMLElement) {
    const request = [item.id, item.run_id, item.revision, decision].join("/");
    returnFocusTo(control);
    setBusy(true);
    setError(null);
    try {
      const latest = await approvals.refetch();
      if (latest.error) throw latest.error;
      const current = latest.data?.some((candidate) => candidate.id === item.id
        && candidate.revision === item.revision && candidate.run_id === item.run_id && candidate.state === "pending");
      if (!current) throw new Error("This approval changed. Review the current request.");
      await desktop.replySessionApproval(
        item.project_id, item.session_id, item.id, item.revision, keys.keyFor(request), decision,
      );
      keys.succeeded(request);
      await client.invalidateQueries({ queryKey: ["session-approvals"] });
      await client.invalidateQueries({ queryKey: ["coding-sessions"] });
    } catch (reason) {
      keys.failed(request, reason);
      setError(asError(reason, "Approval failed."));
    } finally {
      setBusy(false);
    }
  }

  const projectName = (id: string) => projects.data?.find((project) => project.id === id)?.name ?? id;
  return (
    <section className="panel">
      <h1 ref={heading} tabIndex={-1}>Approvals</h1>
      <p>SIMULATION — approving edits only a private temporary file. Every action needs your explicit decision.</p>
      <ErrorNotice error={error ?? approvals.error} />
      {approvals.isPending ? <p role="status">Loading approvals…</p> : null}
      <button type="button" disabled={busy} onClick={() => void approvals.refetch()}>Refresh approvals</button>
      {approvals.data?.length === 0 ? <p>No approvals pending.</p> : null}
      <ul className="session-list">
        {approvals.data?.map((item) => {
          const disabled = busy || approvals.isFetching || item.state !== "pending";
          return (
            <li key={item.id}>
              <h2>{item.action}</h2>
              <p>Project: {projectName(item.project_id)} · Session: {item.session_id} · Run: {item.run_id}</p>
              <ul>{item.resources.map((resource, index) => <li key={index} className="approval-resource">{resource}</li>)}</ul>
              <button type="button" onClick={() => onOpenSession(item.project_id, item.session_id)}>Open session</button>
              <button type="button" disabled={disabled}
                onClick={(event) => void reply(item, "once", event.currentTarget)}>Approve once</button>
              <button type="button" disabled={disabled}
                onClick={(event) => void reply(item, "reject", event.currentTarget)}>Deny</button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
