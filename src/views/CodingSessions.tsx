import { useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { SessionCursor, SessionEvent, SessionSnapshot } from "../desktop";
import { asError, errorCode } from "../desktopError";
import { ErrorNotice } from "../ui";
import { useFocusReturn } from "./focusReturn";
import { useRetainedKeys } from "./retainedKeys";
import { isNewerSequence, isSettled, reduceSessionEvents } from "./sessionReplay";
import { useSessionStops } from "./sessionStops";
import { describeEvent, promptLimitMessage, promptTooLong, sessionLabel, sessionStatus } from "./sessionText";
import "./CodingSessions.css";

const PAGE_SIZE = 100;

type Activity = { events: SessionEvent[]; cursor: SessionCursor | null; hasMore: boolean };
const noActivity: Activity = { events: [], cursor: null, hasMore: false };

export function CodingSessions(props: { projectId: string; sessionId?: string }) {
  return <SessionBrowser key={`${props.projectId}/${props.sessionId ?? ""}`} {...props} />;
}

function SessionBrowser({ projectId, sessionId }: { projectId: string; sessionId?: string }) {
  const sessions = useQuery({
    queryKey: ["coding-sessions", projectId],
    queryFn: () => desktop.listCodingSessions(projectId, null),
  });
  const [selected, setSelected] = useState(sessionId ?? "");
  return (
    <section className="panel">
      <h1>Sessions · simulation</h1>
      <p>
        Local activity only. The simulator edits only a private temporary file, and only after you approve it. Session
        outcomes do not update project health or task completion.
      </p>
      <ErrorNotice error={sessions.error} />
      {sessions.isPending ? <p role="status">Loading sessions…</p> : null}
      <button type="button" onClick={() => void sessions.refetch()}>Reload sessions</button>
      {sessions.data?.length === 0 ? <p>No sessions yet. Start a simulated session from a task in Plan.</p> : null}
      <ul className="session-list">
        {sessions.data?.map((session) => (
          <li key={session.id}>
            <button type="button" aria-pressed={selected === session.id}
              onClick={() => setSelected(session.id)}>{session.id}</button>
            {` ${sessionLabel(session.state)} · Outcome: ${sessionLabel(session.outcome)}`}
          </li>
        ))}
      </ul>
      {selected ? <SessionDetail key={selected} projectId={projectId} sessionId={selected} /> : null}
    </section>
  );
}

/** Events can be read past the snapshot's own high-water mark, so the page cursor extends it. */
function project(snapshot: SessionSnapshot, { events, cursor }: Activity) {
  const asOf = cursor && isNewerSequence(cursor.as_of_seq, snapshot.cursor.as_of_seq)
    ? cursor.as_of_seq : snapshot.cursor.as_of_seq;
  try {
    const base = { ...snapshot, cursor: { ...snapshot.cursor, as_of_seq: asOf } };
    return { session: reduceSessionEvents(base, events).session, error: null };
  } catch (reason) {
    return { session: snapshot.session, error: asError(reason, "Activity unavailable.") };
  }
}

function SessionDetail({ projectId, sessionId }: { projectId: string; sessionId: string }) {
  const client = useQueryClient();
  const snapshot = useQuery({
    queryKey: ["session-snapshot", projectId, sessionId],
    queryFn: () => desktop.getSessionSnapshot(projectId, sessionId),
  });
  const grant = useQuery({
    queryKey: ["session-grant", projectId],
    queryFn: () => desktop.getSessionGrant(projectId),
  });
  const [activity, setActivity] = useState(noActivity);
  const [prompt, setPrompt] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<Error | null>(null);
  const [stopped, setStopped] = useState(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const returnFocusTo = useFocusReturn(busy, heading);
  const keys = useRetainedKeys();
  const stops = useSessionStops(projectId, heading);
  const current = useMemo(() => snapshot.data ? project(snapshot.data, activity) : null, [snapshot.data, activity]);

  async function load(from: SessionSnapshot, control: HTMLElement) {
    returnFocusTo(control);
    setBusy(true);
    setError(null);
    try {
      const cursor = activity.cursor ?? { ...from.cursor, after_seq: "0" };
      const page = await desktop.getSessionEvents(projectId, cursor, PAGE_SIZE);
      setActivity(({ events }) => {
        const known = new Set(events.map((event) => event.id));
        return {
          events: [...events, ...page.events.filter((event) => !known.has(event.id))],
          cursor: page.cursor,
          hasMore: page.has_more,
        };
      });
    } catch (reason) {
      setError(asError(reason, "Activity unavailable."));
      if (errorCode(reason) === "cursor_reset") {
        setActivity(noActivity);
        await snapshot.refetch();
      }
    } finally {
      setBusy(false);
    }
  }

  /** A failed action may still have changed the session, so its state is always read again. */
  async function refresh() {
    await snapshot.refetch();
    void client.invalidateQueries({ queryKey: ["coding-sessions", projectId] });
  }

  async function resume(runId: string, control: HTMLElement) {
    const request = `resume/${runId}/${prompt}`;
    returnFocusTo(control);
    setBusy(true);
    setError(null);
    setStopped(false);
    stops.beginStart();
    try {
      await desktop.resumeSimulatedSession(projectId, sessionId, keys.keyFor(request), prompt);
      keys.succeeded(request);
      setPrompt("");
    } catch (reason) {
      if (await stops.stoppedSince(new Set([runId]))) {
        keys.succeeded(request);
        setStopped(true);
      } else {
        keys.failed(request, reason);
        setError(asError(reason, "Session action failed."));
      }
    }
    await refresh();
    setBusy(false);
  }

  if (!snapshot.data || !current) {
    return (
      <section className="session-controls">
        <h2>Session activity</h2>
        <ErrorNotice error={snapshot.error} />
        {snapshot.isPending ? <p role="status">Loading activity…</p>
          : <button type="button" onClick={() => void snapshot.refetch()}>Retry activity</button>}
      </section>
    );
  }

  const data = snapshot.data;
  const { session } = current;
  const settled = session.state === "idle" || session.state === "interrupted";
  const tooLong = promptTooLong(prompt);
  const canLoad = !activity.cursor || activity.hasMore
    || isNewerSequence(data.cursor.after_seq, activity.cursor.after_seq);
  return (
    <section className="session-controls">
      <h2 ref={heading} tabIndex={-1}>Session activity</h2>
      <ErrorNotice error={error ?? snapshot.error ?? current.error} />
      <ErrorNotice error={stops.error} />
      {stopped ? <p role="status">You stopped this run before it finished starting.</p> : null}
      <p>Folder: {session.root}</p>
      <p>{sessionStatus(session)}</p>
      <label>Resume prompt
        <textarea value={prompt} onChange={(event) => setPrompt(event.target.value)} />
      </label>
      {tooLong ? <p role="alert">{promptLimitMessage}</p> : null}
      <button type="button" disabled={busy || !grant.data || !settled || !prompt.trim() || tooLong}
        onClick={(event) => void resume(session.run_id, event.currentTarget)}>Resume simulated session</button>
      <button type="button" disabled={isSettled(session.state) || stops.isStopping(session)}
        onClick={(event) => void stops.stop(session, event.currentTarget, refresh)}>Stop session</button>
      <button type="button" disabled={busy || !canLoad}
        onClick={(event) => void load(data, event.currentTarget)}>
        {activity.cursor ? "Load newer activity" : "Load activity"}
      </button>
      <button type="button" disabled={busy} onClick={() => {
        setActivity(noActivity);
        setError(null);
        void snapshot.refetch();
      }}>Reset activity</button>
      <ol className="session-activity">
        {activity.events.map((event) => (
          <li key={event.id}>
            <time dateTime={event.occurred_at}>{new Date(event.occurred_at).toLocaleString()}</time>
            {" · "}<span>{describeEvent(event.payload)}</span>
          </li>
        ))}
      </ol>
    </section>
  );
}
