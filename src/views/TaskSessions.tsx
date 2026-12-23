import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import { asError } from "../desktopError";
import { ErrorNotice } from "../ui";
import { useFocusReturn } from "./focusReturn";
import { useRetainedKeys } from "./retainedKeys";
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
    queryKey: ["session-grant", projectId],
    queryFn: () => desktop.getSessionGrant(projectId),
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
  const trigger = useRef<HTMLButtonElement>(null);
  const returnFocusTo = useFocusReturn(busy, trigger);
  const keys = useRetainedKeys();
  const tooLong = prompt !== null && promptTooLong(prompt);
  const hasDraft = Boolean(prompt?.trim());
  useEffect(() => onDraftChange?.(hasDraft), [hasDraft, onDraftChange]);

  async function act(action: () => Promise<unknown>, control: HTMLElement | null) {
    returnFocusTo(control);
    setBusy(true);
    setError(null);
    try {
      await action();
      await client.invalidateQueries({ queryKey: ["coding-sessions", projectId] });
      await client.invalidateQueries({ queryKey: ["session-grant", projectId] });
      await client.invalidateQueries({ queryKey: ["session-approvals"] });
    } catch (reason) {
      setError(asError(reason, "Session operation failed."));
    } finally {
      setBusy(false);
    }
  }

  async function start(text: string) {
    try {
      await desktop.startSimulatedSession(projectId, taskId, keys.keyFor(text), text);
    } catch (reason) {
      keys.failed(text, reason);
      throw reason;
    }
    keys.clear();
    setPrompt(null);
    returnFocusTo(trigger.current);
  }

  return (
    <section className="task-sessions" aria-label="Task coding sessions">
      <h3>Coding sessions · simulation</h3>
      <p>No tools execute, project files change, network calls occur, or AI credits are consumed.</p>
      {!project?.trusted ? <p>Trust this folder before enabling simulated sessions.</p> : null}
      <ErrorNotice error={error ?? grant.error ?? sessions.error} />
      {grant.isPending || sessions.isPending ? <p role="status">Loading sessions…</p> : null}
      <button type="button" disabled={busy || !project?.trusted || grant.isPending || grant.isError}
        onClick={(event) => void act(() => desktop.setSessionEnabled(projectId, !grant.data), event.currentTarget)}>
        {grant.data ? "Disable simulated sessions" : "Enable simulated sessions"}
      </button>
      <button type="button" ref={trigger} disabled={busy || !grant.data || !project?.trusted} onClick={() => {
        keys.clear();
        setPrompt("");
      }}>Start simulated session</button>
      {prompt !== null ? (
        <form onSubmit={(event) => {
          event.preventDefault();
          if (!prompt.trim() || tooLong) return;
          const { submitter } = event.nativeEvent as SubmitEvent;
          void act(() => start(prompt), submitter ?? trigger.current);
        }}>
          <fieldset disabled={busy}>
            <legend>Review simulated session</legend>
            <p>Folder: {project?.root_path}</p>
            <label>Initial prompt
              <textarea autoFocus required value={prompt} onChange={(event) => setPrompt(event.target.value)} />
            </label>
            {tooLong ? <p role="alert">{promptLimitMessage}</p> : null}
            <p>Simulation only. Task status will not change.</p>
            <button type="submit" disabled={!prompt.trim() || tooLong}>Confirm simulated start</button>
            <button type="button" onClick={() => {
              keys.clear();
              setPrompt(null);
              trigger.current?.focus();
            }}>Cancel</button>
          </fieldset>
        </form>
      ) : null}
      <label>Link local session
        <select value={link} onChange={(event) => setLink(event.target.value)}>
          <option value="">Choose saved session</option>
          {available.data?.map((session) => (
            <option key={session.id} value={session.id}>{session.id} · {sessionLabel(session.state)}</option>
          ))}
        </select>
      </label>
      <button type="button" disabled={busy || !link}
        onClick={(event) => void act(() => desktop.linkTaskSession(projectId, taskId, link), event.currentTarget)}>
        Link session
      </button>
      {sessions.data?.length === 0 ? <p>No linked sessions.</p> : (
        <ul>
          {sessions.data?.map((session) => (
            <li key={session.id}>
              {`${sessionLabel(session.state)} · ${sessionLabel(session.outcome)} · ${session.id}`}
              {onOpenSession ? (
                <button type="button" aria-label={`Open activity for ${session.id}`}
                  onClick={() => onOpenSession(session.id)}>Open activity</button>
              ) : null}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
