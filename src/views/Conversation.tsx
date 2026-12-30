import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent, ReactNode, RefObject } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { CodingSession, SessionEvent, SessionProviderKind } from "../desktop";
import { asError, errorCode } from "../desktopError";
import { displayPath, ErrorNotice, Icon } from "../ui";
import { ApprovalRequest, type ApprovalReply } from "./ApprovalDetail";
import { useApprovalReplies } from "./approvalReplies";
import { explainReadiness, isClaudeReady, useClaudeReadiness } from "./ClaudeAccess";
import { buildConversation, type ConversationItem, type ToolCall } from "./conversationItems";
import { DeleteSession } from "./DeleteSession";
import { useFocusReturn } from "./focusReturn";
import { useRetainedKeys } from "./retainedKeys";
import { useSessionActivity } from "./sessionActivity";
import { isSettled } from "./sessionReplay";
import { useSessionConsent, type SessionConsent } from "./sessionConsent";
import { useSessionDraft } from "./sessionDrafts";
import { useSessionStops } from "./sessionStops";
import { promptLimitMessage, promptTooLong, providerName, sessionLook } from "./sessionText";

/** How many messages are drawn at first. Older ones are read but wait for the user to ask. */
const VISIBLE_ITEMS = 200;
/** How far from the end, in pixels, a reader still counts as being at the bottom. */
const BOTTOM_MARGIN = 40;

const clock = new Intl.DateTimeFormat(undefined, { timeStyle: "short" });
const dayAndClock = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
const callEndings = { running: "running", succeeded: "", failed: "failed", unfinished: "did not finish" };

export function SessionStatus({ session }: { session: Pick<CodingSession, "state" | "outcome"> }) {
  const { label, icon, tone } = sessionLook(session);
  return <span className="session-state" data-tone={tone}><Icon name={icon} size={14} />{label}</span>;
}

function MessageTime({ at }: { at: string }) {
  const date = new Date(at);
  const today = date.toDateString() === new Date().toDateString();
  return <time dateTime={at}>{(today ? clock : dayAndClock).format(date)}</time>;
}

function ToolCalls({ calls }: { calls: ToolCall[] }) {
  const failed = calls.filter((call) => call.state === "failed").length;
  return (
    <details className="tool-calls">
      <summary>
        {`${calls.length} ${calls.length === 1 ? "step" : "steps"}: ${calls[calls.length - 1].label}`}
        {failed ? <span className="tool-failure">{` · ${failed} failed`}</span> : null}
      </summary>
      <ul>
        {calls.map((call, index) => (
          <li key={index}>
            {call.label}
            {callEndings[call.state] ? (
              <span className={call.state === "failed" ? "tool-failure" : undefined}>{` · ${callEndings[call.state]}`}</span>
            ) : null}
          </li>
        ))}
      </ul>
    </details>
  );
}

type Asked = { provider: SessionProviderKind | undefined; project: string; queue: string; busy: boolean; onReply: ApprovalReply };

function Message({ item, asked }: { item: ConversationItem; asked: Asked }) {
  switch (item.kind) {
    case "prompt":
    case "reply":
      return (
        <li className={item.kind === "prompt" ? "message-prompt" : "message-reply"}>
          <span className="visually-hidden">{item.kind === "prompt" ? "You: " : "Agent: "}</span>
          <p>{item.text}</p>
          <MessageTime at={item.at} />
        </li>
      );
    case "tools":
      return <li><ToolCalls calls={item.calls} /></li>;
    case "approval":
      return <li><ApprovalRequest approval={item.approval} {...asked} /></li>;
    case "note":
      return <li className="message-note" data-tone={item.tone}>{item.text}</li>;
  }
}

/** Text that is still being written. It keeps its own state, so that nothing else is drawn again. */
function LiveDraft({ session, events, onGrow }: { session: CodingSession; events: SessionEvent[]; onGrow: () => void }) {
  const text = useSessionDraft(session, events);
  useLayoutEffect(onGrow, [text, onGrow]);
  // The finished message is announced instead.
  return text ? <li className="message-reply message-draft" aria-live="off"><p>{text}</p></li> : null;
}

/** Keeps the end in view while the reader is there, and leaves them alone when they have scrolled back. */
function useFollowedEnd(area: RefObject<HTMLElement | null>, items: unknown, working: boolean, showAll: boolean) {
  const atEnd = useRef(true);
  /** A request that is too tall to show whole, and where its start was put in view. */
  const tall = useRef<{ request: HTMLElement; top: number } | null>(null);
  const lastHeight = useRef<number | null>(null);
  const follow = useCallback(() => {
    const element = area.current;
    if (!element || !atEnd.current) return;
    const request = [...element.querySelectorAll<HTMLElement>(".approval-request")].at(-1);
    if (request && request.offsetHeight + BOTTOM_MARGIN > element.clientHeight) {
      // Reading it starts at its top. The user scrolls from there.
      if (tall.current?.request === request) return;
      element.scrollTop = Math.max(0, request.offsetTop - BOTTOM_MARGIN / 2);
      tall.current = { request, top: element.scrollTop };
      return;
    }
    tall.current = null;
    element.scrollTop = element.scrollHeight;
  }, [area]);
  useLayoutEffect(() => {
    const element = area.current;
    if (!element) return;
    if (lastHeight.current !== null) {
      element.scrollTop += element.scrollHeight - lastHeight.current;
      lastHeight.current = null;
    } else follow();
  }, [area, follow, items, working, showAll]);
  useEffect(() => {
    const element = area.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(follow);
    observer.observe(element);
    return () => observer.disconnect();
  }, [area, follow]);
  return {
    follow,
    onScroll() {
      const element = area.current;
      // Putting a tall request in view is no sign that the reader went back.
      if (tall.current?.request.isConnected && element && Math.abs(element.scrollTop - tall.current.top) <= 1) return;
      if (element) atEnd.current = element.scrollHeight - element.scrollTop - element.clientHeight <= BOTTOM_MARGIN;
    },
    /** Call before adding messages above the ones being read. */
    holdPosition() {
      atEnd.current = false;
      lastHeight.current = area.current?.scrollHeight ?? null;
    },
  };
}

/** Why nothing can continue this session any more, or null when something still can. */
function whyEnded({ provider, state, grant_generation }: CodingSession, consent: SessionConsent): string | null {
  if (state === "failed") return "This session failed and can't be continued.";
  if (state !== "idle" && state !== "interrupted") return null;
  if (consent.outdated) return `${consent.outdated} This session can't be continued.`;
  if (!consent.isKnown) return null;
  if (!consent.enabled) {
    return `${provider === "claude" ? "Claude is" : "Simulated sessions are"} off for this project, so this session can't be continued.`;
  }
  return consent.generation === grant_generation ? null
    : "Consent was given again after this session started, so this session can't be continued.";
}

function composerHint({ state, outcome }: CodingSession): ReactNode {
  switch (state) {
    case "awaiting_approval":
      return "Approve or deny the request above to continue. You can already write your next message.";
    case "unknown":
      return "Devpulse can't tell whether this run is still active. Stop it before you continue.";
    case "starting":
    case "running":
      return "You can write now and send when this run finishes.";
    default:
      return (outcome === "failed" ? "The last run failed. You can still continue. "
        : outcome === "unknown" ? "Devpulse can't tell whether the last run finished. You can still continue. " : "")
        + "Enter to send, Shift+Enter for a new line.";
  }
}

export function Conversation({ projectId, sessionId, title, listed, draft, onDraftChange, onNewSession, onDeleted }: {
  projectId: string;
  sessionId: string;
  title: string;
  /** The session as the list knows it, shown until its own activity is read. */
  listed: CodingSession | undefined;
  draft: string;
  onDraftChange: (update: (draft: string) => string) => void;
  onNewSession: () => void;
  onDeleted: () => void;
}) {
  const client = useQueryClient();
  const activity = useSessionActivity(projectId, sessionId);
  const { session, events, prompts, approvals } = activity;
  const shown = session ?? listed;
  const provider = shown?.provider;
  const projects = useQuery({ queryKey: ["projects"], queryFn: desktop.listProjects });
  const project = projects.data?.find((item) => item.id === projectId)?.name ?? projectId;
  const consent = useSessionConsent(projectId, provider ?? "claude", Boolean(provider));
  const ended = session ? whyEnded(session, consent) : null;
  const resumable = session?.state === "idle" || session?.state === "interrupted";
  const allowed = resumable && !ended && consent.enabled;
  const usesClaude = provider === "claude";
  const check = useClaudeReadiness(usesClaude && allowed);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<Error | null>(null);
  const [stopped, setStopped] = useState(false);
  const [showAll, setShowAll] = useState(false);
  const transcript = useRef<HTMLDivElement>(null);
  const message = useRef<HTMLTextAreaElement>(null);
  const returnFocusTo = useFocusReturn(sending, message);
  const returnFocusToCheck = useFocusReturn(check.isFetching, message);
  const keys = useRetainedKeys();
  const stops = useSessionStops(projectId, message);
  const replies = useApprovalReplies(message);
  const items = useMemo(() => buildConversation(events, prompts, approvals), [events, prompts, approvals]);
  const problem = error ?? stops.error ?? replies.error ?? consent.error ?? (check.isFetching ? null : check.error);
  // Whatever appears above the message box moves the requests too.
  const queue = [activity.error ? "activity" : "", problem?.message ?? "", stopped ? "stopped" : "",
    ...approvals.filter(({ state }) => state === "pending").map(({ id }) => id)].join(" ");
  const visible = showAll ? items : items.slice(-VISIBLE_ITEMS);
  const working = session?.state === "starting" || session?.state === "running";
  const { follow, onScroll, holdPosition } = useFollowedEnd(transcript, items, working, showAll);

  /** A failed action may still have changed the session, so its state is always read again. */
  async function refresh() {
    await activity.refetch();
    void client.invalidateQueries({ queryKey: ["coding-sessions", projectId] });
  }

  async function send(runId: string, prompt: string) {
    const request = `resume/${runId}/${prompt}`;
    returnFocusTo(message.current);
    setSending(true);
    setError(null);
    setStopped(false);
    stops.beginStart();
    // A run that did not start may mean that Claude Code changed since it was checked.
    let started = false;
    try {
      const resumed = await desktop.resumeCodingSession(projectId, sessionId, keys.keyFor(request), prompt);
      started = !usesClaude || resumed.outcome !== "failed";
      keys.succeeded(request);
      // Anything written while the request was pending is the next message.
      onDraftChange((current) => current === prompt ? "" : current);
    } catch (reason) {
      if (await stops.stoppedSince(new Set([runId]))) {
        keys.succeeded(request);
        started = true;
        setStopped(true);
      } else {
        keys.failed(request, reason);
        setError(asError(reason, "Session action failed."));
      }
    }
    if (usesClaude && !started) void check.refetch();
    await refresh();
    setSending(false);
  }

  function sendOnEnter(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key !== "Enter" || event.shiftKey) return;
    event.preventDefault();
    // Still held down from a button that had the focus before.
    if (event.repeat) return;
    // Enter also confirms text in an input method editor. Some browsers report that only as key code 229.
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    event.currentTarget.form?.requestSubmit();
  }

  const settled = !session || isSettled(session.state);
  const tooLong = promptTooLong(draft);
  const canSend = !sending && allowed && (!usesClaude || isClaudeReady(check)) && !!draft.trim() && !tooLong;
  const notReady = usesClaude && allowed && !isClaudeReady(check)
    ? check.isFetching || !check.isFetched ? "Checking Claude Code…"
      : check.isError ? "Devpulse couldn't check Claude Code, so you can't send yet."
      : explainReadiness(check.data!) : null;
  if (activity.error && errorCode(activity.error) === "not_found") {
    return (
      <div className="session-empty">
        <p role="status">
          This session is no longer in Devpulse. {usesClaude ? "Claude sessions are removed 30 days after their last activity." : null}
        </p>
        <button type="button" className="button secondary compact" onClick={onNewSession}>Start a new session</button>
      </div>
    );
  }
  return (
    <>
      <header className="conversation-heading">
        <div className="conversation-title">
          <h2 title={title}>{title}</h2>
          {provider ? (
            <p>{`${providerName(provider)}. ${usesClaude ? "Every edit needs your approval. " : ""}Doesn't change task status or project health.`}</p>
          ) : null}
        </div>
        {provider ? <span className="status-pill conversation-kind">{providerName(provider)}</span> : null}
        {shown ? <SessionStatus session={shown} /> : null}
        {shown ? (
          <DeleteSession session={shown} title={title} offered={isSettled(shown.state)} disabled={sending} onDeleted={onDeleted} />
        ) : null}
      </header>
      <div className="transcript" ref={transcript} onScroll={onScroll} tabIndex={0} role="log" aria-label="Messages"
        aria-busy={activity.isLoading}>
        {activity.isLoading && !items.length ? <p className="message-note">Loading messages…</p> : null}
        {visible.length < items.length ? (
          <button type="button" className="text-button" onClick={() => {
            holdPosition();
            setShowAll(true);
            transcript.current?.focus({ preventScroll: true });
          }}>Show earlier messages</button>
        ) : null}
        <ol>
          {session && visible.length === items.length ? (
            <li className="message-note">{`${providerName(session.provider)} in ${displayPath(session.root)}`}</li>
          ) : null}
          {visible.map((item) => (
            <Message key={item.id} item={item} asked={{
              provider, project, queue, busy: replies.busy,
              onReply: (approval, decision, control) => void replies.reply(approval, decision, control),
            }} />
          ))}
          {session ? <LiveDraft session={session} events={events} onGrow={follow} /> : null}
          {working ? <li className="message-note">Working…</li> : null}
        </ol>
      </div>
      <form className="composer" onSubmit={(event) => {
        event.preventDefault();
        if (canSend && session) void send(session.run_id, draft);
      }}>
        {activity.error ? (
          <div className="composer-error">
            <ErrorNotice error={activity.error} />
            <button type="button" className="button secondary compact" onClick={activity.retry}>Retry</button>
          </div>
        ) : null}
        <ErrorNotice error={problem} />
        {stopped ? <p role="status">You stopped this run before it finished starting.</p> : null}
        <label className="visually-hidden" htmlFor="session-message">Message</label>
        <div className="composer-row">
          <textarea id="session-message" ref={message} rows={1} value={draft} placeholder="Continue this session"
            aria-describedby="session-message-hint" aria-invalid={tooLong || undefined}
            onChange={(event) => {
              const { value } = event.currentTarget;
              onDraftChange(() => value);
            }}
            onKeyDown={sendOnEnter} />
          {settled ? <button key="send" type="submit" className="button primary" disabled={!canSend}>Send</button> : (
            <button key="stop" type="button" className="button secondary" aria-label="Stop session"
              disabled={stops.isStopping(session)}
              onClick={(event) => void stops.stop(session, event.currentTarget, refresh)}>Stop</button>
          )}
        </div>
        {tooLong ? <p role="alert" className="warning-text">{promptLimitMessage}</p> : null}
        <p className="composer-hint" id="session-message-hint">
          {session ? ended ?? notReady ?? composerHint(session) : null}
        </p>
        {ended ? (
          <button type="button" className="button secondary compact" onClick={onNewSession}>Start a new session</button>
        ) : notReady && check.isFetched ? (
          <button type="button" className="button secondary compact" disabled={check.isFetching} onClick={(event) => {
            returnFocusToCheck(event.currentTarget);
            void check.refetch();
          }}>{check.isFetching ? "Checking…" : "Check again"}</button>
        ) : null}
      </form>
    </>
  );
}
