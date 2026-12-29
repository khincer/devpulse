import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { CodingSession } from "../desktop";
import { ErrorNotice, Icon } from "../ui";
import { Conversation, SessionStatus } from "./Conversation";
import "./Inbox.css";
import "./CodingSessions.css";

type CodingSessionsProps = { projectId: string; sessionId?: string; onOpenPlan: () => void };

export function CodingSessions(props: CodingSessionsProps) {
  return <SessionBrowser key={`${props.projectId}/${props.sessionId ?? ""}`} {...props} />;
}

function SessionBrowser({ projectId, sessionId, onOpenPlan }: CodingSessionsProps) {
  const sessions = useQuery({
    queryKey: ["coding-sessions", projectId],
    queryFn: () => desktop.listCodingSessions(projectId, null),
  });
  const titles = useQuery({
    queryKey: ["coding-sessions", projectId, "titles"],
    queryFn: () => desktop.listSessionTitles(projectId),
  });
  const [selected, setSelected] = useState(sessionId ?? "");
  const [drafts, setDrafts] = useState<Record<string, string>>({});

  // Titles arrive newest first. A session without one follows, named by its ID.
  const order = new Map(titles.data?.map((item, index) => [item.session_id, { index, title: item.title }]));
  const place = ({ id }: CodingSession) => order.get(id)?.index ?? order.size;
  const title = (id: string) => order.get(id)?.title.replace(/\s+/g, " ").trim() || id;
  const list = [...sessions.data ?? []].sort((a, b) => place(a) - place(b));
  // Chosen once, so a session that appears later never replaces the one being read.
  if (!selected && list.length && !titles.isPending) setSelected(list[0].id);

  function reload() {
    void sessions.refetch();
    void titles.refetch();
  }

  if (!selected) {
    return (
      <>
        <header className="page-heading">
          <div className="heading-text"><h1>Sessions</h1></div>
          <button type="button" className="button secondary" onClick={reload}><Icon name="refresh" />Reload sessions</button>
        </header>
        <section className="panel" aria-label="Sessions">
          {sessions.error ? <div className="request-error"><ErrorNotice error={sessions.error} /></div>
            : sessions.isPending || list.length ? <p className="section-note" role="status">Loading sessions…</p> : (
              <div className="session-empty">
                <p>No sessions yet. Start a simulated session from a task in Plan.</p>
                <p>
                  The simulator edits only a private temporary file, and only after you approve it. Sessions don't change
                  task status or project health.
                </p>
                <button type="button" className="button primary" onClick={onOpenPlan}>Open Plan</button>
              </div>
            )}
        </section>
      </>
    );
  }

  const listed = list.find((session) => session.id === selected);
  return (
    <div className="sessions-view">
      <aside className="session-browser" aria-label="Session list">
        <header>
          <h1>Sessions</h1>
          <button type="button" className="add-icon" aria-label="Reload sessions" title="Reload sessions"
            onClick={reload}><Icon name="refresh" /></button>
        </header>
        <ErrorNotice error={sessions.error ?? titles.error} />
        <ul aria-label="Sessions">
          {list.map((session) => (
            <li key={session.id}>
              <button type="button" className="session-choice" aria-pressed={selected === session.id}
                title={title(session.id)} onClick={() => setSelected(session.id)}>
                <span>{title(session.id)}</span>
                <SessionStatus session={session} />
              </button>
            </li>
          ))}
        </ul>
        <p>New sessions start from a task in <button type="button" className="text-button" onClick={onOpenPlan}>Plan</button>.</p>
      </aside>
      <section className="conversation" aria-label="Conversation">
        <select className="session-picker" aria-label="Session" value={selected}
          onChange={(event) => setSelected(event.target.value)}>
          {listed ? null : <option value={selected}>{title(selected)}</option>}
          {list.map((session) => <option key={session.id} value={session.id}>{title(session.id)}</option>)}
        </select>
        <Conversation key={selected} projectId={projectId} sessionId={selected} title={title(selected)} listed={listed}
          draft={drafts[selected] ?? ""}
          onDraftChange={(update) => setDrafts((current) => ({ ...current, [selected]: update(current[selected] ?? "") }))} />
      </section>
    </div>
  );
}
