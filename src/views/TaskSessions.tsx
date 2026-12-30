import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { CodingSession } from "../desktop";
import { asError } from "../desktopError";
import { ErrorNotice, displayPath } from "../ui";
import { useFocusReturn } from "./focusReturn";
import { useRetainedKeys } from "./retainedKeys";
import { isSettled } from "./sessionReplay";
import { useSessionStops } from "./sessionStops";
import { promptLimitMessage, promptTooLong, sessionLabel } from "./sessionText";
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
  const grant = useQuery({
    queryKey: ["session-grant", projectId, "fake"],
    queryFn: () => desktop.getSessionGrant(projectId, "fake"),
  });
  const sessions = useQuery({
    queryKey: ["coding-sessions", projectId, taskId],
    queryFn: () => desktop.listCodingSessions(projectId, taskId),
  });
  const available = useQuery({
    queryKey: ["coding-sessions", projectId],
    queryFn: () => desktop.listCodingSessions(projectId, null),
  });
  const [prompt, setPrompt] = useState<string | null>(null);
  const [link, setLink] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<Error | null>(null);
  const [stopped, setStopped] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const activeArea = useRef<HTMLDivElement>(null);
  const returnFocusTo = useFocusReturn(busy, trigger);
  const keys = useRetainedKeys();
  const stops = useSessionStops(projectId, activeArea);
  const tooLong = prompt !== null && promptTooLong(prompt);
  const hasDraft = Boolean(prompt?.trim());
  useEffect(() => onDraftChange?.(hasDraft), [hasDraft, onDraftChange]);

  async function refresh() {
    await client.invalidateQueries({ queryKey: ["coding-sessions", projectId] });
    await client.invalidateQueries({ queryKey: ["session-grant", projectId, "fake"] });
    await client.invalidateQueries({ queryKey: ["session-approvals"] });
  }

  async function act(action: () => Promise<unknown>, control: HTMLElement | null) {
    returnFocusTo(control);
    setBusy(true);
    setError(null);
    setStopped(false);
    try {
      await action();
      await refresh();
    } catch (reason) {
      setError(asError(reason, "Session operation failed."));
    } finally {
      setBusy(false);
    }
  }

  async function start(text: string) {
    const known = new Set([...sessions.data ?? [], ...available.data ?? []].map((session) => session.run_id));
    stops.beginStart();
    try {
      await desktop.startCodingSession(projectId, taskId, "fake", keys.keyFor(text), text);
    } catch (reason) {
      if (await stops.stoppedSince(known)) {
        keys.clear();
        setStopped(true);
        // Focus belongs to the stop the user just made, not to the form.
        returnFocusTo(null);
        return;
      }
      keys.failed(text, reason);
      throw reason;
    }
    keys.clear();
    setPrompt(null);
    returnFocusTo(trigger.current);
  }

  const active = sessions.data?.filter((session) => !isSettled(session.state)) ?? [];
  const settled = sessions.data?.filter((session) => isSettled(session.state)) ?? [];
  const describe = (session: CodingSession) => (
    <>
      {`${sessionLabel(session.state)} · ${sessionLabel(session.outcome)} · ${session.id}`}
      {onOpenSession ? (
        <button type="button" className="button secondary compact" aria-label={`Open activity for ${session.id}`}
          onClick={() => onOpenSession(session.id)}>Open activity</button>
      ) : null}
    </>
  );

  return (
    <section className="task-sessions" aria-label="Task coding sessions">
      <h3>Coding sessions · simulation</h3>
      <p className="plan-muted">
        A local simulator edits only a private temporary file, and only after you approve it. It changes no project
        files, uses no network, and consumes no AI credits.
      </p>
      {!project?.trusted ? <p>Trust this folder before enabling simulated sessions.</p> : null}
      <ErrorNotice error={error ?? grant.error ?? sessions.error} />
      {grant.isPending || sessions.isPending ? <p role="status">Loading sessions…</p> : null}
      <div className="row-actions">
        <button type="button" className="button secondary compact" disabled={busy || !project?.trusted || grant.isPending || grant.isError}
          onClick={(event) => void act(() => desktop.setSessionEnabled(projectId, "fake", !grant.data, 0), event.currentTarget)}>
          {grant.data ? "Disable simulated sessions" : "Enable simulated sessions"}
        </button>
        <button type="button" className="button secondary compact" ref={trigger} disabled={busy || !grant.data || !project?.trusted} onClick={() => {
          keys.clear();
          setPrompt("");
        }}>Start simulated session</button>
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
      {prompt !== null ? (
        <form className="form-fields" onSubmit={(event) => {
          event.preventDefault();
          if (!prompt.trim() || tooLong) return;
          const { submitter } = event.nativeEvent as SubmitEvent;
          void act(() => start(prompt), submitter ?? trigger.current);
        }}>
          <fieldset disabled={busy}>
            <legend>Review simulated session</legend>
            <p>Folder: {project && displayPath(project.root_path)}</p>
            <label>Initial prompt
              <textarea rows={4} autoFocus required value={prompt} onChange={(event) => setPrompt(event.target.value)} />
            </label>
            {tooLong ? <p role="alert">{promptLimitMessage}</p> : null}
            <p>Simulation only. Task status will not change.</p>
            <div className="form-actions">
              <button type="submit" className="button primary" disabled={!prompt.trim() || tooLong}>Confirm simulated start</button>
              <button type="button" className="button secondary" onClick={() => {
                keys.clear();
                setPrompt(null);
                trigger.current?.focus();
              }}>Cancel</button>
            </div>
          </fieldset>
        </form>
      ) : null}
      <div className="form-fields session-link">
        <label>Link local session
          <select value={link} onChange={(event) => setLink(event.target.value)}>
            <option value="">Choose saved session</option>
            {available.data?.map((session) => (
              <option key={session.id} value={session.id}>{session.id} · {sessionLabel(session.state)}</option>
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
