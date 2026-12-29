import { useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import { ErrorNotice, Icon } from "../ui";
import { useApprovalReplies } from "./approvalReplies";
import "./CodingSessions.css";
import "./Inbox.css";

export function ApprovalInbox({ onOpenSession }: {
  onOpenSession: (projectId: string, sessionId: string) => void;
}) {
  const projects = useQuery({ queryKey: ["projects"], queryFn: desktop.listProjects });
  const heading = useRef<HTMLHeadingElement>(null);
  const { approvals, busy, error, reply } = useApprovalReplies(heading);

  const projectName = (id: string) => projects.data?.find((project) => project.id === id)?.name ?? id;
  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <h1 ref={heading} tabIndex={-1}>Approvals</h1>
          <p>Simulation. Approving edits only a private temporary file. Every action needs your explicit decision.</p>
        </div>
        <button type="button" className="button secondary" disabled={busy} onClick={() => void approvals.refetch()}>
          <Icon name="refresh" />Refresh approvals
        </button>
      </header>
      {error || approvals.error ? (
        <div className="panel request-error"><ErrorNotice error={error ?? approvals.error} /></div>
      ) : null}
      {approvals.isPending ? <p role="status" className="panel section-note">Loading approvals…</p> : null}
      {approvals.data ? (
        <section className="panel" aria-label="Pending approvals">
          {approvals.data.length === 0 ? <p className="section-note">No approvals pending.</p> : (
            <ul className="inbox-list">
              {approvals.data.map((item) => {
                const disabled = busy || approvals.isFetching || item.state !== "pending";
                return (
                  <li key={item.id}>
                    <div className="inbox-item">
                      <h2>{item.action}</h2>
                      <p>Project: {projectName(item.project_id)} · Session: {item.session_id} · Run: {item.run_id}</p>
                      <ul className="approval-resources" aria-label="Requested resources">
                        {item.resources.map((resource, index) => <li key={index} className="approval-resource">{resource}</li>)}
                      </ul>
                    </div>
                    <div className="row-actions">
                      <button type="button" className="button secondary compact"
                        onClick={() => onOpenSession(item.project_id, item.session_id)}>Open session</button>
                      <button type="button" className="button primary compact" disabled={disabled}
                        onClick={(event) => void reply(item, "once", event.currentTarget)}>Approve once</button>
                      <button type="button" className="button secondary compact" disabled={disabled}
                        onClick={(event) => void reply(item, "reject", event.currentTarget)}>Deny</button>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </section>
      ) : null}
    </>
  );
}
