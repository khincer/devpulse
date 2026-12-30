import { memo, useId, useLayoutEffect, useReducer, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import type { ApprovalDetail, ApprovalRisk, Decision, SessionApproval, SessionProviderKind } from "../desktop";
import { providerName } from "./sessionText";

const risks: Record<ApprovalRisk, string> = {
  runs_code: "This file can run as code or decide what runs. Read the whole change before you approve it.",
  replaces_whole_file: "Text that is only in the current file is lost.",
  replaces_all_matches: "Every place that matches the text before is changed, not only one.",
};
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

/** Replaces what cannot be seen at the end of a line, and points out every other tab. */
function Line({ text }: { text: string }) {
  const end = /[ \t]+(?=\n?$)/.exec(text);
  const body = end ? text.slice(0, end.index) : text.replace(/\n$/, "");
  return (
    <span className="approval-line">
      {body.split("\t").map((part, index) => index ? (
        <span key={index}><span className="approval-mark" role="img" aria-label="Tab">→</span>{"\t"}{part}</span>
      ) : part)}
      {end ? (
        <span className="approval-mark" role="img" aria-label={`${count(end[0].length, "invisible character")} at the end of the line`}>
          {end[0].replaceAll(" ", "·").replaceAll("\t", "→")}
        </span>
      ) : null}
      {text.endsWith("\n") ? "\n" : null}
    </span>
  );
}

function nameLines(numbers: number[]) {
  const names = numbers.slice(0, NAMED_LINES).map((number) => number.toLocaleString("en-US"));
  const more = numbers.length - names.length;
  if (more) names.push(`${more.toLocaleString("en-US")} more`);
  return `${numbers.length === 1 ? "line" : "lines"} ${new Intl.ListFormat("en").format(names)}`;
}

/** One whole text of a change. Whatever does not fit is reached by scrolling, and a sentence says so. */
const ApprovalText = memo(function ApprovalText({ label, text, empty }: { label: string; text: string | null; empty: string }) {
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
  const marked = lines.flatMap((line, index) => /[ \t]\n?$/.test(line) ? [index + 1] : []);
  return (
    <div className="approval-text">
      <p className="approval-text-label" aria-hidden="true">{label}</p>
      <div ref={area} className="approval-text-area" role="region" aria-label={label} tabIndex={0}>
        {text ? lines.map((line, index) => <Line key={index} text={line} />) : empty}
      </div>
      {text ? (
        <p>
          {`${count(lines.length, "line")}, ${text.endsWith("\n") ? "with" : "without"} a line break at the end.`}
          {marked.length ? ` Spaces or tabs end ${nameLines(marked)}.` : null}
          {scrolls ? <strong>{` Scroll to read ${lines.length === 1 ? "the whole line" : `all ${count(lines.length, "line")}`}.`}</strong> : null}
        </p>
      ) : null}
    </div>
  );
});

function Change({ detail }: { detail: ApprovalDetail }) {
  const { before, after, creates_file } = detail;
  const whole = creates_file || detail.tool === "Write";
  const marks = /\t|[ ](?=\n|$)/.test(`${before ?? ""}\n${after}`);
  return (
    // A new request is announced by what it asks for. Reading the whole texts aloud is up to the user.
    <div className="approval-change" aria-live="off">
      <ApprovalText label={whole ? "Before: the whole file now" : "Before: the text to replace"} text={before}
        empty={creates_file ? "The file doesn't exist yet." : "Nothing. The file is empty now."} />
      <ApprovalText label={whole ? "After: the whole new file" : "After: the new text"} text={after}
        empty={whole ? "Nothing. The file will be empty." : "Nothing. The text above is removed."} />
      <p>
        {whole ? null : "Line numbers count from the start of each text, not of the file. "}
        {marks ? "Outlined marks stand for what you can't see: · is a space at the end of a line, → is a tab." : null}
      </p>
    </div>
  );
}

export type ApprovalReply = (approval: SessionApproval, decision: Decision, control: HTMLElement) => void;

/** One request with everything the user needs to decide. Only a complete and current one can be approved. */
export function ApprovalRequest({ approval, provider, project, session, heading: Heading = "h3", busy, onReply, children }: {
  approval: SessionApproval;
  /** Who runs the session, as stored. Undefined until that is known. */
  provider: SessionProviderKind | undefined;
  project: string;
  session?: string;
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
          <Change detail={detail} />
        </>
      ) : null}
      {problem ? <p id={id} className="approval-problem">{problem}</p> : null}
      <div className="row-actions">
        {children}
        <button type="button" className="button secondary compact" disabled={busy || !pending}
          onClick={(event) => onReply(approval, "reject", event.currentTarget)}>Deny</button>
        <button type="button" className="button primary compact" disabled={busy || !canApprove}
          aria-describedby={problem ? id : undefined}
          onClick={(event) => {
            // Timers stop while the computer sleeps, so the time on screen may be old.
            if (detail && timeLeft(detail.expires_at) === null) lookAgain();
            else onReply(approval, "once", event.currentTarget);
          }}>Approve once</button>
      </div>
    </div>
  );
}
