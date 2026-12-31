import { Fragment, memo, useEffect, useId, useLayoutEffect, useReducer, useRef, useState, useSyncExternalStore, type ClipboardEvent, type KeyboardEvent, type ReactNode } from "react";
import type { ApprovalDetail, ApprovalRisk, Decision, SessionApproval, SessionProviderKind } from "../desktop";
import { providerName } from "./sessionText";

const risks: Record<ApprovalRisk, string> = {
  runs_code: "This file can run as code or decide what runs. Read the whole change before you approve it.",
  replaces_whole_file: "Text that is only in the current file is lost.",
  replaces_all_matches: "Every place that matches the text before is changed, not only one.",
};
/** Scripts written from right to left. Every such block is in one of these ranges. */
const rightToLeft = /[\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufefc\u{10800}-\u{10fff}\u{1e800}-\u{1efff}]/u;
/** How long a request must stay in place before it can be approved, in milliseconds. */
const APPROVAL_WAIT = 1000;
/** How many lines with invisible endings are named one by one. */
const NAMED_LINES = 5;

const count = (value: number, unit: string) => `${value.toLocaleString("en-US")} ${unit}${value === 1 ? "" : "s"}`;

/** What is left until an approval expires, or null once it has. A time that cannot be read has passed. */
function timeLeft(expiresAt: string) {
  const seconds = Math.ceil((Date.parse(expiresAt) - Date.now()) / 1000);
  if (!(seconds > 0)) return null;
  return seconds < 60 ? count(seconds, "second") : count(Math.floor(seconds / 60), "minute");
}

function everySecond(notify: () => void) {
  const timer = setInterval(notify, 1000);
  return () => clearInterval(timer);
}

function describeChange({ tool, creates_file, replace_all, risks }: ApprovalDetail) {
  if (creates_file) return "Creates this file. It doesn't exist yet.";
  if (tool === "Write" || risks.includes("replaces_whole_file")) return "Replaces the whole file.";
  return replace_all ? "Edits every matching place in this file." : "Edits one place in this file.";
}

/** Where the spaces and tabs at the end of a line begin. Reads each character once: a line can be very long. */
function endingStart(line: string) {
  let start = line.endsWith("\n") ? line.length - 1 : line.length;
  while (line[start - 1] === " " || line[start - 1] === "\t") start -= 1;
  return start;
}

/** Keeps the real tabs, so that copied text is what would be written. The style draws the arrows. */
function Tabs({ text, label }: { text: string; label?: string }) {
  return text.split("\t").map((part, index) => index ? (
    <Fragment key={index}>
      <span className="approval-mark approval-tab" role={label && "img"} aria-label={label}>{"\t"}</span>{part}
    </Fragment>
  ) : part);
}

function describeEnding(text: string) {
  const tabs = text.split("\t").length - 1;
  const spaces = text.length - tabs;
  const parts = [spaces ? count(spaces, "space") : null, tabs ? count(tabs, "tab") : null];
  return `${parts.filter(Boolean).join(" and ")} at the end of the line`;
}

/** Points out what cannot be seen: spaces and tabs at the end of a line, and every other tab. */
function Line({ text }: { text: string }) {
  const start = endingStart(text);
  const end = text.endsWith("\n") ? text.length - 1 : text.length;
  const ending = text.slice(start, end);
  return (
    <span className="approval-line">
      <Tabs text={text.slice(0, start)} label="Tab" />
      {ending ? (
        <span className="approval-mark approval-ending" role="img" aria-label={describeEnding(ending)}><Tabs text={ending} /></span>
      ) : null}
      {text.slice(end)}
    </span>
  );
}

function nameLines(numbers: number[]) {
  const names = numbers.slice(0, NAMED_LINES).map((number) => number.toLocaleString("en-US"));
  const more = numbers.length - names.length;
  if (more) names.push(`${more.toLocaleString("en-US")} more`);
  return `${numbers.length === 1 ? "line" : "lines"} ${new Intl.ListFormat("en").format(names)}`;
}

/** Browsers leave out the last line break of a block, so the selected characters are copied as they are. */
function copyExactly(event: ClipboardEvent<HTMLElement>) {
  const selection = getSelection();
  const range = selection?.rangeCount ? selection.getRangeAt(0) : null;
  if (!range || range.collapsed || !event.currentTarget.contains(range.commonAncestorContainer)) return;
  event.clipboardData.setData("text/plain", range.cloneContents().textContent ?? "");
  event.preventDefault();
}

/** One whole text of a change. Whatever does not fit is reached by scrolling, and a sentence says so. */
const ApprovalText = memo(function ApprovalText({ label, text, empty, first = 1, unchanged = false }: {
  label: string;
  text: string | null;
  empty?: string;
  /** The number of the first line. */
  first?: number;
  /** Only shows where the change is. */
  unchanged?: boolean;
}) {
  const area = useRef<HTMLDivElement>(null);
  const [scrolls, setScrolls] = useState(false);
  useLayoutEffect(() => {
    const element = area.current;
    if (!element) return;
    const measure = () => setScrolls(element.scrollHeight > element.clientHeight + 1);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [text]);

  const lines = text?.match(/[^\n]*\n|[^\n]+$/g) ?? [];
  const marked = lines.flatMap((line, index) => /[ \t]\n?$/.test(line) ? [index + first] : []);
  return (
    <div className={unchanged ? "approval-text approval-unchanged" : "approval-text"}>
      <p className="approval-text-label" aria-hidden="true">{label}</p>
      <div ref={area} className="approval-text-area" role="region" aria-label={label} tabIndex={0}
        style={{ counterReset: `line ${first - 1}` }} onCopy={copyExactly}>
        {text ? lines.map((line, index) => <Line key={index} text={line} />) : empty}
      </div>
      {text ? (
        <p>
          {unchanged ? "Stays as it is. " : null}
          {`${count(lines.length, "line")}, ${text.endsWith("\n") ? "with" : "without"} a line break at the end.`}
          {marked.length ? ` Spaces or tabs end ${nameLines(marked)}.` : null}
          {scrolls ? <strong>{` Scroll to read ${lines.length === 1 ? "the whole line" : `all ${count(lines.length, "line")}`}.`}</strong> : null}
        </p>
      ) : null}
    </div>
  );
});

function Change({ detail }: { detail: ApprovalDetail }) {
  const { before, after, creates_file, place } = detail;
  const whole = creates_file || detail.tool === "Write";
  const around = place?.around;
  const marks = [before, after, around?.above, around?.below].some((text) => text && /\t| (?=\n|$)/.test(text));
  const first = place?.line ?? 1;
  const breaks = (text: string | null | undefined) => (text ?? "").split("\n").length - 1;
  return (
    // A new request is announced by what it asks for. Reading the whole texts aloud is up to the user.
    <div className="approval-change" aria-live="off">
      {place && place.matches > 1 ? (
        <p>{count(place.matches, "place")} match. The line numbers{around ? " and the unchanged text" : ""} are those of the first one.</p>
      ) : null}
      {around?.above ? <ApprovalText label="Unchanged: just above" text={around.above} first={first - breaks(around.above)} unchanged /> : null}
      <ApprovalText label={whole ? "Before: the whole file now" : "Before: the text to replace"} text={before} first={first}
        empty={creates_file ? "The file doesn't exist yet." : "Nothing. The file is empty now."} />
      <ApprovalText label={whole ? "After: the whole new file" : "After: the new text"} text={after} first={first}
        empty={whole ? "Nothing. The file will be empty." : "Nothing. The text to replace is removed."} />
      {around?.below ? <ApprovalText label="Unchanged: just below" text={around.below} first={first + breaks(before)} unchanged /> : null}
      <p>
        {place && !around ? "Devpulse can't show the unchanged text around this change exactly, so look at the file if its place matters. " : null}
        {around && !around.above ? "The change begins at the start of the file. " : null}
        {around && !around.below ? "Nothing follows it in the file. " : null}
        {marks ? "Outlined marks stand for what you can't see: · is a space at the end of a line, → is a tab." : null}
      </p>
    </div>
  );
}

/**
 * Whether nothing moved for a while. A request can appear under a pointer that is about to click, or move
 * there because another one left, and nobody has read it then.
 */
function useSettled(situation: string) {
  const [settled, setSettled] = useState<string | null>(null);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(situation), APPROVAL_WAIT);
    return () => {
      clearTimeout(timer);
      setSettled(null);
    };
  }, [situation]);
  return settled === situation;
}

/** A held key clicks a button again and again, also one that got the focus meanwhile. */
function ignoreHeldKey(event: KeyboardEvent) {
  if (event.repeat && (event.key === "Enter" || event.key === " ")) event.preventDefault();
}

export type ApprovalReply = (approval: SessionApproval, decision: Decision, control: HTMLElement) => void;

/** One request with everything the user needs to decide. Only a complete and current one can be approved. */
export function ApprovalRequest({ approval, provider, project, session, queue, heading: Heading = "h3", busy, onReply, children }: {
  approval: SessionApproval;
  /** Who runs the session, as stored. Undefined until that is known. */
  provider: SessionProviderKind | undefined;
  project: string;
  session?: string;
  /** The requests on screen, in order. A change can move this one. */
  queue: string;
  heading?: "h2" | "h3";
  busy: boolean;
  onReply: ApprovalReply;
  /** More actions. */
  children?: ReactNode;
}) {
  const id = useId();
  const { detail } = approval;
  const left = useSyncExternalStore(everySecond, () => detail && timeLeft(detail.expires_at));
  const [, lookAgain] = useReducer((times: number) => times + 1, 0);
  const pending = approval.state === "pending";
  const expired = detail !== null && detail !== undefined && left === null;
  const canApprove = pending && !expired && (provider === "fake" || (provider === "claude" && !!detail));
  const settled = useSettled([approval.id, approval.revision, queue, canApprove && !busy].join("/"));
  /** A press that began too early does not count, even if it ends in time. */
  const early = useRef(false);
  useEffect(() => {
    // The click of a press follows its end at once. One that comes later, as from a screen reader, is another one.
    const ended = () => setTimeout(() => { early.current = false; });
    const ends = ["pointerup", "pointercancel", "keyup", "blur"];
    for (const end of ends) window.addEventListener(end, ended);
    return () => { for (const end of ends) window.removeEventListener(end, ended); };
  }, []);
  const press = () => { early.current = !settled; };
  const rightToLeftText = [...approval.resources, detail?.path, detail?.before, detail?.after, detail?.place?.around?.above, detail?.place?.around?.below]
    .some((text) => text && rightToLeft.test(text));
  const problem = expired ? "The time to approve this has run out. You can still deny it."
    : !provider ? "You can approve this once Devpulse knows which agent asks."
    : provider === "claude" && !detail ? "Loading the full change. You can approve it once it is shown." : null;

  return (
    <div className="approval-request">
      <Heading>{approval.action}</Heading>
      <dl className="approval-facts">
        <div><dt>Agent</dt><dd>{provider ? providerName(provider) : "Not known yet"}</dd></div>
        {detail ? <div><dt>Tool</dt><dd>{detail.tool}</dd></div> : null}
        <div><dt>Project</dt><dd>{project}</dd></div>
        {session ? <div><dt>Session</dt><dd>{session}</dd></div> : null}
        {detail ? <div><dt>File</dt><dd className="approval-resource">{detail.path}</dd></div> : null}
        {detail ? <div><dt>Time left</dt><dd aria-live="off">{left ?? "None"}</dd></div> : null}
      </dl>
      {!detail && approval.resources.length ? (
        <ul className="approval-resources" aria-label="Requested resources">
          {approval.resources.map((resource, index) => <li key={index} className="approval-resource">{resource}</li>)}
        </ul>
      ) : null}
      {provider === "fake" ? <p>Simulation. Approving edits only a private temporary file.</p> : null}
      {detail ? (
        <>
          <p className="approval-effect">{describeChange(detail)}</p>
          {detail.risks.length ? (
            <ul className="approval-risks" aria-label="Risks">
              {detail.risks.map((risk) => <li key={risk}>{risks[risk]}</li>)}
            </ul>
          ) : null}
          {detail.risks.includes("runs_code") ? null : <p>Your tools may still run this file.</p>}
          <Change detail={detail} />
        </>
      ) : null}
      {rightToLeftText ? (
        <p className="approval-notice">
          This request has right-to-left letters, as in Arabic or Hebrew. They are shown one by one from left to right, in
          the order they have in the file, so those words look reversed.
        </p>
      ) : null}
      {problem ? <p id={id} className="approval-problem">{problem}</p> : null}
      <div className="row-actions">
        {children}
        <button type="button" className="button secondary compact" disabled={busy || !pending} onKeyDown={ignoreHeldKey}
          onClick={(event) => {
            if (event.detail <= 1) onReply(approval, "reject", event.currentTarget);
          }}>Deny</button>
        <button type="button" className="button primary compact" disabled={busy || !canApprove}
          aria-describedby={problem ? id : undefined}
          // Unlike `disabled`, this keeps the focus here during the wait.
          aria-disabled={(canApprove && !busy && !settled) || undefined}
          onPointerDown={press}
          onKeyDown={(event) => {
            ignoreHeldKey(event);
            if (!event.repeat) press();
          }}
          onClick={(event) => {
            const ignored = !settled || early.current || event.detail > 1;
            early.current = false;
            if (ignored) return;
            // Timers stop while the computer sleeps, so the time on screen may be old.
            if (detail && timeLeft(detail.expires_at) === null) lookAgain();
            else onReply(approval, "once", event.currentTarget);
          }}>Approve once</button>
      </div>
    </div>
  );
}
