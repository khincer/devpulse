import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { CodingSession } from "../desktop";
import { ErrorNotice, Icon } from "../ui";
import { Conversation, SessionStatus } from "./Conversation";
import { NewSession } from "./NewSession";
import { useSessionStops } from "./sessionStops";
import { sessionOrigin } from "./sessionText";
import "./Inbox.css";
import "./CodingSessions.css";

type CodingSessionsProps = { projectId: string; sessionId?: string; onOpenPlan: () => void };

function focusOpener(view: HTMLElement | null) {
  for (const opener of view?.querySelectorAll<HTMLElement>("[data-new-session]") ?? []) {
    // Focusing a hidden button does nothing.
    opener.focus();
    if (document.activeElement === opener) return;
  }
}

export function CodingSessions(props: CodingSessionsProps) {
  return <SessionBrowser key={`${props.projectId}/${props.sessionId ?? ""}`} {...props} />;
}

function SessionBrowser({ projectId, sessionId, onOpenPlan }: CodingSessionsProps) {
  const client = useQueryClient();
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
  /** Left out at once, because a list that was read before can still arrive. */
  const [deleted, setDeleted] = useState<readonly string[]>([]);
  const [creating, setCreating] = useState(false);
  const [stopped, setStopped] = useState(false);
  const view = useRef<HTMLDivElement>(null);
  const messages = useRef<HTMLDivElement>(null);
  const conversation = useRef<HTMLElement>(null);
  const closed = useRef<"cancelled" | "started" | null>(null);
  const moveFocus = useRef(false);
  const stops = useSessionStops(projectId, messages);

  // A new session is what to read next. Otherwise focus goes back to the button that opened the form, or to the
  // one that is shown in its place now.
  useEffect(() => {
    if (creating || !closed.current) return;
    const how = closed.current;
    closed.current = null;
    if (how === "started") conversation.current?.focus();
    else focusOpener(view.current);
  }, [creating]);

  // After a deletion, the next conversation is what to read, or a new session if there is none.
  useEffect(() => {
    if (!moveFocus.current) return;
    moveFocus.current = false;
    if (conversation.current) conversation.current.focus();
    else focusOpener(view.current);
  }, [selected]);

  // Titles arrive newest first. A session without one follows, named by its ID.
  const order = new Map(titles.data?.map((item, index) => [item.session_id, { index, title: item.title, startedAt: item.started_at }]));
  const place = ({ id }: CodingSession) => order.get(id)?.index ?? order.size;
  const title = (id: string) => order.get(id)?.title.replace(/\s+/g, " ").trim() || id;
  const origin = (session: CodingSession) => sessionOrigin(session.provider, order.get(session.id)?.startedAt);
  const list = (sessions.data ?? []).filter(({ id }) => !deleted.includes(id)).sort((a, b) => place(a) - place(b));
  // Chosen once, so a session that appears later never replaces the one being read.
  if (!selected && list.length && !titles.isPending) setSelected(list[0].id);

  function reload() {
    void sessions.refetch();
    void titles.refetch();
  }

  function open() {
    setStopped(false);
    setCreating(true);
  }
  function close(how: "cancelled" | "started") {
    closed.current = how;
    setCreating(false);
  }

  function forget(id: string) {
    const index = list.findIndex((session) => session.id === id);
    moveFocus.current = true;
    setDeleted((current) => [...current, id]);
    setSelected((list[index + 1] ?? list[index - 1])?.id ?? "");
    setDrafts(({ [id]: _, ...others }) => others);
    client.removeQueries({ queryKey: ["session-snapshot", projectId, id] });
    void client.invalidateQueries({ queryKey: ["coding-sessions", projectId] });
  }

  if (creating) {
    return (
      <>
        <header className="page-heading"><div className="heading-text"><h1>Sessions</h1></div></header>
        <div className="panel new-session-panel">
          <div ref={messages} tabIndex={-1}>
            <ErrorNotice error={stops.error} />
            {stopped ? <p role="status">You stopped this start before it finished.</p> : null}
          </div>
          <NewSession projectId={projectId} stops={stops} offerStop onStopped={setStopped} onCancel={() => close("cancelled")}
            onStarted={(session) => {
              setSelected(session.id);
              close("started");
            }} />
        </div>
      </>
    );
  }

  if (!selected) {
    return (
      <div className="sessions-start" ref={view}>
        <header className="page-heading">
          <div className="heading-text"><h1>Sessions</h1></div>
          <button type="button" className="button secondary" onClick={reload}><Icon name="refresh" />Reload sessions</button>
        </header>
        <section className="panel" aria-label="Sessions">
          {sessions.error ? <div className="request-error"><ErrorNotice error={sessions.error} /></div>
            : sessions.isPending || list.length ? <p className="section-note" role="status">Loading sessions…</p> : (
              <div className="session-empty">
                <p>No sessions yet. Each session starts from a task in Plan.</p>
                <p>
                  The simulator edits only a private temporary file, and only after you approve it. Sessions don't change
                  task status or project health.
                </p>
                <div className="row-actions">
                  <button type="button" className="button primary" data-new-session onClick={open}>New session</button>
                  <button type="button" className="button secondary" onClick={onOpenPlan}>Open Plan</button>
                </div>
              </div>
            )}
        </section>
      </div>
    );
  }

  const listed = list.find((session) => session.id === selected);
  return (
    <div className="sessions-view" ref={view}>
      <aside className="session-browser" aria-label="Session list">
        <header>
          <h1>Sessions</h1>
          <button type="button" className="add-icon" aria-label="New session" title="New session" data-new-session
            onClick={open}><Icon name="add" /></button>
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
                <span className="session-origin">{origin(session)}</span>
                <SessionStatus session={session} />
              </button>
            </li>
          ))}
        </ul>
        <p>Each session starts from a task in <button type="button" className="text-button" onClick={onOpenPlan}>Plan</button>.</p>
      </aside>
      <section className="conversation" aria-label="Conversation" ref={conversation} tabIndex={-1}>
        <select className="session-picker" aria-label="Session" value={selected}
          onChange={(event) => setSelected(event.target.value)}>
          {listed ? null : <option value={selected}>{title(selected)}</option>}
          {list.map((session) => <option key={session.id} value={session.id}>{`${title(session.id)} · ${origin(session)}`}</option>)}
        </select>
        <button type="button" className="add-icon session-new" aria-label="New session" title="New session" data-new-session
          onClick={open}><Icon name="add" /></button>
        <Conversation key={selected} projectId={projectId} sessionId={selected} title={title(selected)} listed={listed} onNewSession={open}
          onDeleted={() => forget(selected)}
          draft={drafts[selected] ?? ""}
          onDraftChange={(update) => setDrafts((current) => ({ ...current, [selected]: update(current[selected] ?? "") }))} />
      </section>
    </div>
  );
}
