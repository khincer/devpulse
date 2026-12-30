import { useRef } from "react";
import { useQueries, useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import { ErrorNotice, Icon } from "../ui";
import { ApprovalRequest } from "./ApprovalDetail";
import { useApprovalReplies } from "./approvalReplies";
import "./CodingSessions.css";
import "./Inbox.css";

export function ApprovalInbox({ onOpenSession }: {
  onOpenSession: (projectId: string, sessionId: string) => void;
}) {
  const projects = useQuery({ queryKey: ["projects"], queryFn: desktop.listProjects });
  const heading = useRef<HTMLHeadingElement>(null);
  const { approvals, busy, error, reply } = useApprovalReplies(heading);

  // Only the stored session says who asks.
  const sessions = useQueries({
    queries: [...new Set(approvals.data?.map((item) => item.project_id))].map((projectId) => ({
      queryKey: ["coding-sessions", projectId],
      queryFn: () => desktop.listCodingSessions(projectId, null),
    })),
  });
  const providers = new Map(sessions.flatMap(({ data }) => data ?? []).map((session) => [session.id, session.provider]));
  const problem = error ?? approvals.error ?? sessions.find((query) => query.error)?.error ?? null;

  // The error is drawn above the requests, so it moves them too.
  const queue = [problem ? "error" : "", ...approvals.data?.map(({ id }) => id) ?? []].join(" ");

  const projectName = (id: string) => projects.data?.find((project) => project.id === id)?.name ?? id;
  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <h1 ref={heading} tabIndex={-1}>Approvals</h1>
          <p>Every action needs your explicit decision.</p>
        </div>
        <button type="button" className="button secondary" disabled={busy} onClick={() => void approvals.refetch()}>
          <Icon name="refresh" />Refresh approvals
        </button>
      </header>
      {problem ? (
        <div className="panel request-error"><ErrorNotice error={problem} /></div>
      ) : null}
      {approvals.isPending ? <p role="status" className="panel section-note">Loading approvals…</p> : null}
      {approvals.data ? (
        <section className="panel" aria-label="Pending approvals">
          {approvals.data.length === 0 ? <p className="section-note">No approvals pending.</p> : (
            <ul className="inbox-list">
              {approvals.data.map((item) => (
                <li key={item.id}>
                  <ApprovalRequest approval={item} provider={providers.get(item.session_id)} heading="h2"
                    project={projectName(item.project_id)} session={item.session_id} busy={busy}
                    queue={queue}
                    onReply={(approval, decision, control) => void reply(approval, decision, control)}>
                    <button type="button" className="button secondary compact"
                      onClick={() => onOpenSession(item.project_id, item.session_id)}>Open session</button>
                  </ApprovalRequest>
                </li>
              ))}
            </ul>
          )}
        </section>
      ) : null}
    </>
  );
}
