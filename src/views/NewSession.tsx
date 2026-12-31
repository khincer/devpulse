import { useCallback, useEffect, useId, useMemo, useRef, useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { CodingSession, SessionProviderKind } from "../desktop";
import { asError } from "../desktopError";
import { displayPath, ErrorNotice } from "../ui";
import { ClaudeAccess, isClaudeReady, useClaudeReadiness } from "./ClaudeAccess";
import { useFocusReturn } from "./focusReturn";
import { planKey } from "./planView";
import { useRetainedKeys } from "./retainedKeys";
import { useSessionConsent, type SessionConsent } from "./sessionConsent";
import { isSettled } from "./sessionReplay";
import type { useSessionStops } from "./sessionStops";
import { promptLimitMessage, promptTooLong } from "./sessionText";
import "./CodingSessions.css";

export const trustFirst = "Trust this folder in Project settings before you start a session.";

const providers: Record<SessionProviderKind, { name: string; about: string; tools: string }> = {
  fake: {
    name: "Simulation",
    about: "A local simulator edits only a private temporary file, and only after you approve it. It changes no project files, uses no network, and consumes no AI credits.",
    tools: "Edits one private temporary file, and only after you approve it.",
  },
  claude: {
    name: "Claude",
    about: "Runs the Claude Code that is installed on this computer, in this project's folder.",
    tools: "Read, Glob and Grep run without asking. Edit and Write need your approval every time.",
  },
};

type NewSessionProps = {
  projectId: string;
  /** The task that the form was opened from. Without one, the user chooses it. */
  taskId?: string;
  stops: ReturnType<typeof useSessionStops>;
  /** Offers to stop a start that is still pending, for a view that does not list running sessions. */
  offerStop?: boolean;
  /** Whether the user stopped the latest start before it finished. */
  onStopped: (stopped: boolean) => void;
  onStarted: (session: CodingSession) => void;
  onCancel: () => void;
  /** Reports whether an unsent prompt would be lost by closing this form. */
  onDraftChange?: (hasDraft: boolean) => void;
};

/** Whether a failed session ran at all, and why it failed in the words that Devpulse saved with it. */
async function readFailure(projectId: string, sessionId: string) {
  try {
    const { cursor } = await desktop.getSessionSnapshot(projectId, sessionId);
    const { events } = await desktop.getSessionEvents(projectId, { ...cursor, after_seq: "0" });
    const messages = events.flatMap(({ payload }) => payload.type === "error_reported" ? [payload.message] : []);
    return {
      ran: events.some(({ payload }) => payload.type === "state_changed" && payload.state === "running"),
      message: messages.at(-1) ?? "The session could not start.",
    };
  } catch {
    return { ran: false, message: "This session failed. Open it in Sessions to see what happened." };
  }
}

export function NewSession(props: NewSessionProps) {
  const { projectId, taskId, stops, offerStop, onStopped, onStarted, onCancel, onDraftChange } = props;
  const client = useQueryClient();
  const id = useId();
  const projects = useQuery({ queryKey: ["projects"], queryFn: desktop.listProjects });
  const project = projects.data?.find((item) => item.id === projectId);
  const trusted = Boolean(project?.trusted);
  const plan = useQuery({ queryKey: planKey(projectId), queryFn: () => desktop.getProjectPlan(projectId) });
  const sessions = useQuery({
    queryKey: ["coding-sessions", projectId], queryFn: () => desktop.listCodingSessions(projectId, null),
  });
  const check = useClaudeReadiness(trusted);
  // Until the gate is known to be open, nothing on screen says that Claude exists.
  const offersClaude = Boolean(check.data && check.data.state !== "gate_closed");
  // Stays while it is checked again, so that the button keeps its place.
  const firstCheckFailed = !check.data && check.errorUpdateCount > 0;
  const consents: Record<SessionProviderKind, SessionConsent> = {
    fake: useSessionConsent(projectId, "fake", trusted),
    claude: useSessionConsent(projectId, "claude", trusted && offersClaude),
  };

  const [choice, setChoice] = useState<SessionProviderKind>("fake");
  const [chosenTask, setChosenTask] = useState(taskId ?? "");
  const [prompt, setPrompt] = useState("");
  /** The provider whose session is being reviewed. */
  const [reviewing, setReviewing] = useState<SessionProviderKind | null>(null);
  /** The runs that existed before the pending start, or null if they were not known. */
  const [starting, setStarting] = useState<{ known: ReadonlySet<string> | null } | null>(null);
  const [error, setError] = useState<Error | null>(null);
  /** Whether Devpulse refused to start Claude. Claude Code may have changed since it was checked. */
  const [refused, setRefused] = useState(false);
  const [rechecking, setRechecking] = useState(false);
  const keys = useRetainedKeys();

  const provider = offersClaude ? choice : "fake";
  const consent = consents[provider];
  const checking = provider === "claude" && (rechecking || check.isFetching);
  // A check that runs during the review keeps the step open, but nothing can start until it is done.
  const usable = trusted && consent.enabled && (provider === "fake" || isClaudeReady(check) || (reviewing === "claude" && checking));
  const tasks = plan.data?.tasks ?? [];
  const task = tasks.find((item) => item.id === chosenTask);
  const tooLong = promptTooLong(prompt);
  const complete = usable && Boolean(task) && Boolean(prompt.trim()) && !tooLong;
  const review = reviewing === provider && complete;
  const busy = starting !== null || consents.fake.saving || consents.claude.saving;

  const heading = useRef<HTMLElement>(null);
  const showHeading = useCallback((element: HTMLElement | null) => { heading.current = element; }, []);
  const opened = useRef(false);
  const access = useRef<HTMLDivElement>(null);
  const promptBox = useRef<HTMLTextAreaElement>(null);
  const nextFocus = useMemo(() => ({
    get current(): HTMLElement | null { return promptBox.current ?? access.current ?? heading.current; },
  }), []);
  const returnFocusTo = useFocusReturn(busy || rechecking || check.isFetching, nextFocus);

  const hasDraft = Boolean(prompt.trim());
  useEffect(() => {
    onDraftChange?.(hasDraft);
    return () => onDraftChange?.(false);
  }, [hasDraft, onDraftChange]);
  // Opening the form moves focus to its heading. So does a change that removed the focused control. From there
  // it goes on to the prompt when there is nothing to read first.
  const canWrite = usable && !review;
  useEffect(() => {
    if (!opened.current || !document.activeElement || document.activeElement === document.body) heading.current?.focus();
    opened.current = true;
  }, [review, trusted]);
  useEffect(() => {
    if (canWrite && chosenTask && document.activeElement === heading.current) promptBox.current?.focus();
  }, [canWrite, chosenTask]);

  function act(control: HTMLElement) {
    returnFocusTo(control);
    clearError();
    setReviewing(null);
  }
  function clearError() {
    setError(null);
    setRefused(false);
  }

  /** Looks at Claude Code again. The review stays open only if Claude can still be used. */
  async function recheck() {
    setRechecking(true);
    const { data, isSuccess } = await check.refetch();
    if (!isSuccess || data.state !== "ready") setReviewing((current) => current === "claude" ? null : current);
    setRechecking(false);
  }

  async function start(control: HTMLElement | null) {
    if (busy || checking || !task) return;
    const text = prompt;
    const request = JSON.stringify([projectId, task.id, provider, text]);
    // Every list of this project's sessions counts. The list of titles has no runs and adds nothing.
    const lists = client.getQueriesData<Partial<CodingSession>[]>({ queryKey: ["coding-sessions", projectId] });
    const known = new Set(lists.flatMap(([, list]) => list ?? []).flatMap(({ run_id }) => run_id ?? []));
    returnFocusTo(control);
    setStarting({ known: sessions.isSuccess ? known : null });
    clearError();
    onStopped(false);
    stops.beginStart();
    let failure: Error | null = null;
    let wasRefused = false;
    try {
      const session = await desktop.startCodingSession(projectId, task.id, provider, keys.keyFor(request), text);
      // The answer is final, so trying again is a new request.
      keys.clear();
      const failed = session.outcome === "failed" ? await readFailure(projectId, session.id) : null;
      // An answer that was lost can arrive after the run, which may have failed by then.
      if (!failed || failed.ran) {
        void refresh();
        onStarted(session);
        return;
      }
      failure = new Error(failed.message);
      wasRefused = provider === "claude";
    } catch (reason) {
      if (await stops.stoppedSince(known)) {
        keys.clear();
        onStopped(true);
        // Focus belongs to the stop the user just made, not to the form.
        returnFocusTo(null);
      } else {
        keys.failed(request, reason);
        failure = asError(reason, "The session could not start.");
      }
    }
    await refresh();
    setError(failure);
    setRefused(wasRefused);
    setStarting(null);
    if (wasRefused) await recheck();
  }

  async function refresh() {
    await client.invalidateQueries({ queryKey: ["coding-sessions", projectId] });
    await client.invalidateQueries({ queryKey: ["session-grant", projectId, provider] });
    await client.invalidateQueries({ queryKey: ["session-approvals"] });
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!complete) return;
    if (review) return void start((event.nativeEvent as SubmitEvent).submitter);
    clearError();
    setReviewing(provider);
  }

  const known = starting?.known;
  const pending = known && sessions.data?.find((item) =>
    !known.has(item.run_id) && item.provider === provider && !isSettled(item.state));
  const cancel = <button type="button" className="button secondary" onClick={onCancel}>Cancel</button>;
  const { name, tools } = providers[provider];

  if (!project || !trusted) {
    return (
      <div className="form-fields new-session">
        <h3 ref={showHeading} tabIndex={-1}>New session</h3>
        {project ? <p role="status">{trustFirst}</p>
          : projects.isPending ? <p role="status">Loading project…</p> : <ErrorNotice error={projects.error} />}
        <div className="form-actions">{cancel}</div>
      </div>
    );
  }

  return (
    <form className="form-fields new-session" onSubmit={submit}>
      <fieldset disabled={busy}>
        <legend ref={showHeading} tabIndex={-1}>{review ? "Review session" : "New session"}</legend>
        {review && task ? (
          <>
            <dl className="session-review">
              <div><dt>Folder</dt><dd className="path">{displayPath(project.root_path)}</dd></div>
              <div><dt>Task</dt><dd>{task.input.title}</dd></div>
              <div><dt>Agent</dt><dd>{name}</dd></div>
              {provider === "claude" ? <div><dt>Version</dt><dd>{checking ? "Checking…" : `Claude Code ${check.data?.version}`}</dd></div> : null}
              <div><dt>Tools</dt><dd>{tools}</dd></div>
              <div><dt>Prompt</dt><dd className="session-review-prompt">{prompt}</dd></div>
            </dl>
            <p>Starting a session doesn't change the status of its task.</p>
          </>
        ) : (
          <>
            {taskId ? null : tasks.length > 0 ? (
              <label>Task
                <select required value={chosenTask} onChange={(event) => setChosenTask(event.target.value)}>
                  <option value="">Choose a task</option>
                  {tasks.map((item) => <option key={item.id} value={item.id}>{item.input.title}</option>)}
                </select>
              </label>
            ) : plan.isSuccess ? (
              <p>This project has no tasks yet. Add one in Plan, then start a session from it.</p>
            ) : plan.isPending ? <p role="status">Loading tasks…</p> : null}
            <ErrorNotice error={plan.error} />
            {offersClaude ? (
              <fieldset className="provider-choice">
                <legend>Agent</legend>
                {(["fake", "claude"] as const).map((kind) => (
                  <div key={kind}>
                    <label>
                      <input type="radio" name={`${id}-provider`} value={kind} checked={provider === kind}
                        aria-describedby={`${id}-${kind}`} onChange={() => {
                          clearError();
                          setChoice(kind);
                        }} />
                      {providers[kind].name}
                    </label>
                    <p id={`${id}-${kind}`}>{providers[kind].about}</p>
                  </div>
                ))}
              </fieldset>
            ) : (
              <div className="provider-choice">
                <strong>{providers.fake.name}</strong>
                <p>{providers.fake.about}</p>
                {check.isFetching ? <p role="status">Checking which agents are available…</p> : null}
                <ErrorNotice error={check.error} />
                {firstCheckFailed ? (
                  <button type="button" className="button secondary compact" disabled={check.isFetching} onClick={(event) => {
                    returnFocusTo(event.currentTarget);
                    void check.refetch();
                  }}>{check.isFetching ? "Checking…" : "Check again"}</button>
                ) : null}
              </div>
            )}
            <div className="provider-access" ref={access} tabIndex={-1} role="group" aria-label={`${name} access`}>
              {provider === "claude" ? <ClaudeAccess check={check} consent={consent} onAct={act} /> : (
                <>
                  {consent.isLoading ? <p role="status">Loading…</p> : consent.isKnown ? (
                    <>
                      <p role="status">Simulated sessions are {consent.enabled ? "on" : "off"} for this project.</p>
                      {consent.enabled ? (
                        <p id={`${id}-turn-off`}>Turning them off also stops the running ones in this project.</p>
                      ) : null}
                      <button type="button" className="button secondary compact"
                        aria-describedby={consent.enabled ? `${id}-turn-off` : undefined} onClick={(event) => {
                        act(event.currentTarget);
                        void consent.change(!consent.enabled);
                      }}>{consent.enabled ? "Disable simulated sessions" : "Enable simulated sessions"}</button>
                    </>
                  ) : null}
                  <ErrorNotice error={consent.error} />
                </>
              )}
            </div>
            {usable && (taskId || tasks.length > 0) ? (
              <label>Initial prompt
                <textarea rows={4} ref={promptBox} required value={prompt} onChange={(event) => setPrompt(event.target.value)} />
              </label>
            ) : null}
            {usable && tooLong ? <p role="alert">{promptLimitMessage}</p> : null}
          </>
        )}
        <ErrorNotice error={error} />
        {refused && (review || isClaudeReady(check)) ? (
          <button type="button" className="button secondary compact" disabled={checking} onClick={(event) => {
            returnFocusTo(event.currentTarget);
            void recheck();
          }}>{checking ? "Checking…" : "Check again"}</button>
        ) : null}
        <div className="form-actions">
          {review ? (
            <>
              <button type="submit" key="start" className="button primary" disabled={checking}>{starting ? "Starting…" : "Start session"}</button>
              <button type="button" className="button secondary" onClick={() => {
                clearError();
                setReviewing(null);
              }}>Back</button>
            </>
          ) : usable && (taskId || tasks.length > 0) ? (
            <button type="submit" key="review" className="button primary" disabled={!complete}>Review</button>
          ) : null}
          {cancel}
        </div>
      </fieldset>
      <p role="status">{starting ? "Starting the session. This can take up to 20 seconds." : review && checking ? "Checking Claude Code…" : null}</p>
      {offerStop && pending ? (
        <button type="button" className="button secondary compact" disabled={stops.isStopping(pending)}
          onClick={(event) => void stops.stop(pending, event.currentTarget, refresh)}>Stop this start</button>
      ) : null}
    </form>
  );
}
