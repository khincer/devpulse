import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent, RefObject } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { CodingSession, Decision, SessionApproval } from "../desktop";
import { asError } from "../desktopError";
import { displayPath, ErrorNotice, Icon } from "../ui";
import { useApprovalReplies } from "./approvalReplies";
import { buildConversation, type ConversationItem, type ToolCall } from "./conversationItems";
import { useFocusReturn } from "./focusReturn";
import { useRetainedKeys } from "./retainedKeys";
import { useSessionActivity } from "./sessionActivity";
import { isSettled } from "./sessionReplay";
import { useSessionStops } from "./sessionStops";
import { promptLimitMessage, promptTooLong, sessionLook } from "./sessionText";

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

type Reply = (approval: SessionApproval, decision: Decision, control: HTMLElement) => void;

function ApprovalRequest({ approval, busy, onReply }: { approval: SessionApproval; busy: boolean; onReply: Reply }) {
  return (
    <div className="approval-request">
      <div>
        <h3>{approval.action}</h3>
        {approval.resources.length ? (
          <ul className="approval-resources" aria-label="Requested resources">
            {approval.resources.map((resource, index) => <li key={index} className="approval-resource">{resource}</li>)}
          </ul>
        ) : null}
        <p>Simulation. Approving edits only a private temporary file.</p>
      </div>
      <div className="row-actions">
        <button type="button" className="button secondary compact" disabled={busy}
          onClick={(event) => onReply(approval, "reject", event.currentTarget)}>Deny</button>
        <button type="button" className="button primary compact" disabled={busy}
          onClick={(event) => onReply(approval, "once", event.currentTarget)}>Approve once</button>
      </div>
    </div>
  );
}

function Message({ item, busy, onReply }: { item: ConversationItem; busy: boolean; onReply: Reply }) {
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
      return <li><ApprovalRequest approval={item.approval} busy={busy} onReply={onReply} /></li>;
    case "note":
      return <li className="message-note" data-tone={item.tone}>{item.text}</li>;
  }
}

/** Keeps the end in view while the reader is there, and leaves them alone when they have scrolled back. */
function useFollowedEnd(area: RefObject<HTMLElement | null>, content: unknown) {
  const atEnd = useRef(true);
  const lastHeight = useRef<number | null>(null);
  useLayoutEffect(() => {
    const element = area.current;
    if (!element) return;
    if (lastHeight.current !== null) {
      element.scrollTop += element.scrollHeight - lastHeight.current;
      lastHeight.current = null;
    } else if (atEnd.current) element.scrollTop = element.scrollHeight;
  }, [area, content]);
  useEffect(() => {
    const element = area.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      if (atEnd.current) element.scrollTop = element.scrollHeight;
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [area]);
  return {
    onScroll() {
      const element = area.current;
      if (element) atEnd.current = element.scrollHeight - element.scrollTop - element.clientHeight <= BOTTOM_MARGIN;
    },
    /** Call before adding messages above the ones being read. */
    holdPosition() {
      atEnd.current = false;
      lastHeight.current = area.current?.scrollHeight ?? null;
    },
  };
}

function composerHint(session: CodingSession | undefined, hasGrant: boolean | undefined) {
  if (!session) return "";
  switch (session.state) {
    case "failed":
      return "This session failed and can't be continued. Start a new one from a task in Plan.";
    case "awaiting_approval":
      return "Approve or deny the request above to continue. You can already write your next message.";
    case "unknown":
      return "Devpulse can't tell whether this run is still active. Stop it before you continue.";
    case "starting":
    case "running":
      return "You can write now and send when this run finishes.";
    case "idle":
    case "interrupted":
      return hasGrant === false
        ? "Simulated sessions are off for this project. Turn them on from a task in Plan to continue."
        : "Enter to send, Shift+Enter for a new line.";
  }
}

export function Conversation({ projectId, sessionId, title, listed, draft, onDraftChange }: {
  projectId: string;
  sessionId: string;
  title: string;
  /** The session as the list knows it, shown until its own activity is read. */
  listed: CodingSession | undefined;
  draft: string;
  onDraftChange: (update: (draft: string) => string) => void;
}) {
  const client = useQueryClient();
  const activity = useSessionActivity(projectId, sessionId);
  const { session, events, prompts, approvals } = activity;
  const grant = useQuery({
    queryKey: ["session-grant", projectId, "fake"],
    queryFn: () => desktop.getSessionGrant(projectId, "fake"),
  });
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<Error | null>(null);
  const [stopped, setStopped] = useState(false);
  const [showAll, setShowAll] = useState(false);
  const transcript = useRef<HTMLDivElement>(null);
  const message = useRef<HTMLTextAreaElement>(null);
  const returnFocusTo = useFocusReturn(sending, message);
  const keys = useRetainedKeys();
  const stops = useSessionStops(projectId, message);
  const replies = useApprovalReplies(message);
  const items = useMemo(() => buildConversation(events, prompts, approvals), [events, prompts, approvals]);
  const visible = showAll ? items : items.slice(-VISIBLE_ITEMS);
  const working = session?.state === "starting" || session?.state === "running";
  const { onScroll, holdPosition } = useFollowedEnd(transcript, `${items.length}/${items.at(-1)?.id}/${working}/${showAll}`);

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
    try {
      await desktop.resumeCodingSession(projectId, sessionId, keys.keyFor(request), prompt);
      keys.succeeded(request);
      // Anything written while the request was pending is the next message.
      onDraftChange((current) => current === prompt ? "" : current);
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
    setSending(false);
  }

  function sendOnEnter(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key !== "Enter" || event.shiftKey) return;
    event.preventDefault();
    // Enter also confirms text in an input method editor. Some browsers report that only as key code 229.
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    event.currentTarget.form?.requestSubmit();
  }

  const settled = !session || isSettled(session.state);
  const tooLong = promptTooLong(draft);
  const canSend = !sending && !!grant.data && !!draft.trim() && !tooLong
    && (session?.state === "idle" || session?.state === "interrupted");
  const shown = session ?? listed;
  return (
    <>
      <header className="conversation-heading">
        <div className="conversation-title">
          <h2 title={title}>{title}</h2>
          <p>Simulation. Doesn't change task status or project health.</p>
        </div>
        <span className="status-pill conversation-kind">Simulation</span>
        {shown ? <SessionStatus session={shown} /> : null}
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
            <li className="message-note">{`Simulation in ${displayPath(session.root)}`}</li>
          ) : null}
          {visible.map((item) => (
            <Message key={item.id} item={item} busy={replies.busy}
              onReply={(approval, decision, control) => void replies.reply(approval, decision, control)} />
          ))}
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
        <ErrorNotice error={error ?? stops.error ?? replies.error} />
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
          {composerHint(session, grant.data === undefined ? undefined : !!grant.data)}
        </p>
      </form>
    </>
  );
}
