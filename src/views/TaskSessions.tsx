import { useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { CodingSession } from "../desktop";
import { asError } from "../desktopError";
import { ErrorNotice } from "../ui";
import { useFocusReturn } from "./focusReturn";
import { NewSession, trustFirst } from "./NewSession";
import { isSettled } from "./sessionReplay";
import { useSessionStops } from "./sessionStops";
import { providerName, sessionLabel, sessionLook } from "./sessionText";
import "./CodingSessions.css";

type TaskSessionsProps = {
  projectId: string;
  taskId: string;
  onOpenSession?: (sessionId: string) => void;
  /** Reports whether an unsent prompt would be lost by closing this view. */
  onDraftChange?: (hasDraft: boolean) => void;
};

export function TaskSessions(props: TaskSessionsProps) {
  return <TaskSessionEditor key={`${props.projectId}/${props.taskId}`} {...props} />;
}

function TaskSessionEditor({ projectId, taskId, onOpenSession, onDraftChange }: TaskSessionsProps) {
  const client = useQueryClient();
  const projects = useQuery({ queryKey: ["projects"], queryFn: desktop.listProjects });
  const project = projects.data?.find((item) => item.id === projectId);
  const sessions = useQuery({
    queryKey: ["coding-sessions", projectId, taskId],
    queryFn: () => desktop.listCodingSessions(projectId, taskId),
  });
  const available = useQuery({
    queryKey: ["coding-sessions", projectId],
    queryFn: () => desktop.listCodingSessions(projectId, null),
  });
  const [open, setOpen] = useState(false);
  const [link, setLink] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<Error | null>(null);
  const [stopped, setStopped] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const activeArea = useRef<HTMLDivElement>(null);
  const returnFocusTo = useFocusReturn(busy, trigger);
  const returnFocusOnClose = useFocusReturn(open, trigger);
  const stops = useSessionStops(projectId, activeArea);

  async function refresh() {
    await client.invalidateQueries({ queryKey: ["coding-sessions", projectId] });
    await client.invalidateQueries({ queryKey: ["session-approvals"] });
  }

  async function act(action: () => Promise<unknown>, control: HTMLElement | null) {
    returnFocusTo(control);
    setBusy(true);
    setError(null);
    try {
      await action();
      await refresh();
    } catch (reason) {
      setError(asError(reason, "Session operation failed."));
    } finally {
      setBusy(false);
    }
  }

  function close() {
    returnFocusOnClose(trigger.current);
    setOpen(false);
    setStopped(false);
  }

  const active = sessions.data?.filter((session) => !isSettled(session.state)) ?? [];
  const settled = sessions.data?.filter((session) => isSettled(session.state)) ?? [];
  const progress = (session: CodingSession) => isSettled(session.state) || session.state === "unknown"
    ? sessionLook(session).label : sessionLabel(session.state);
  const describe = (session: CodingSession) => (
    <>
      {`${providerName(session.provider)} · ${progress(session)} · ${session.id}`}
      {onOpenSession ? (
        <button type="button" className="button secondary compact" aria-label={`Open activity for ${session.id}`}
          onClick={() => onOpenSession(session.id)}>Open activity</button>
      ) : null}
    </>
  );

  return (
    <section className="task-sessions" aria-label="Task coding sessions">
      <h3>Coding sessions</h3>
      {project && !project.trusted && !open ? <p>{trustFirst}</p> : null}
      <ErrorNotice error={error ?? sessions.error} />
      {sessions.isPending ? <p role="status">Loading sessions…</p> : null}
      <div className="row-actions">
        <button type="button" className="button secondary compact" ref={trigger} disabled={open || !project?.trusted}
          onClick={() => setOpen(true)}>New session</button>
      </div>
      <div ref={activeArea} tabIndex={-1}>
        <ErrorNotice error={stops.error} />
        {stopped ? <p role="status">You stopped this start before it finished.</p> : null}
        {active.length > 0 ? (
          <>
            <h4>Active sessions</h4>
            <ul className="linked-sessions">
              {active.map((session) => (
                <li key={session.id}>
                  {describe(session)}
                  <button type="button" className="button secondary compact" aria-label={`Stop session ${session.id}`} disabled={stops.isStopping(session)}
                    onClick={(event) => void stops.stop(session, event.currentTarget, refresh)}>Stop</button>
                </li>
              ))}
            </ul>
          </>
        ) : null}
      </div>
      {open ? (
        <NewSession projectId={projectId} taskId={taskId} stops={stops} onStopped={setStopped}
          onStarted={(session) => {
            close();
            // It ran and failed before its answer arrived, so its activity says more than this list.
            if (session.outcome === "failed") onOpenSession?.(session.id);
          }}
          onCancel={close} onDraftChange={onDraftChange} />
      ) : null}
      <div className="form-fields session-link">
        <label>Link local session
          <select value={link} onChange={(event) => setLink(event.target.value)}>
            <option value="">Choose saved session</option>
            {available.data?.map((session) => (
              <option key={session.id} value={session.id}>{`${session.id} · ${providerName(session.provider)} · ${progress(session)}`}</option>
            ))}
          </select>
        </label>
        <button type="button" className="button secondary compact" disabled={busy || !link}
          onClick={(event) => void act(() => desktop.linkTaskSession(projectId, taskId, link), event.currentTarget)}>
          Link session
        </button>
      </div>
      {sessions.data?.length === 0 ? <p>No linked sessions.</p> : null}
      {settled.length > 0 ? <ul className="linked-sessions">{settled.map((session) => <li key={session.id}>{describe(session)}</li>)}</ul> : null}
    </section>
  );
}
