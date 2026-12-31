import { readFileSync } from "node:fs";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { approveOnce, canApprove } from "../approvalTesting";
import type {
  ApprovalDetail, ClaudeReadiness, CodingSession, SessionApproval, SessionCursor, SessionDraft, SessionEvent,
} from "../desktop";
import { CodingSessions } from "./CodingSessions";
import { buildConversation } from "./conversationItems";

vi.mock("./conversationItems", async (original) => {
  const module = await original<typeof import("./conversationItems")>();
  return { ...module, buildConversation: vi.fn(module.buildConversation) };
});

const cannotTell = "Devpulse can't tell whether this finished";
const backend = vi.hoisted(() => ({
  sessions: [] as CodingSession[],
  approvals: [] as SessionApproval[],
  events: [] as SessionEvent[],
  generation: "g" as string | null,
  outdated: false,
  unreadable: false,
  readiness: {} as ClaudeReadiness,
  checks: 0,
  resumes: [] as string[],
  resumed: null as Partial<CodingSession> | null,
  reply: { status: "applied" } as { status: string; reason?: string },
  replies: [] as { revision: number; decision: string }[],
  replied: [] as string[],
  listeners: new Set<(draft: SessionDraft) => void>(),
}));
const find = (id: string) => backend.sessions.find((item) => item.id === id)!;
vi.mock("../desktop", () => ({ desktop: {
  listProjects: async () => [{ id: "p", name: "Demo", root_path: "\\\\?\\D:\\demo", trusted: true }],
  getProjectPlan: async () => ({ milestones: [], tasks: [] }),
  getClaudeReadiness: async () => { backend.checks += 1; return backend.readiness; },
  getSessionGrant: async () => {
    if (backend.unreadable) throw new Error("The consent could not be read.");
    if (backend.outdated) throw Object.assign(new Error("What you agree to has changed."), { code: "disclosure_outdated" });
    return backend.generation ? { project_id: "p", generation: backend.generation, root: "D:/demo" } : null;
  },
  listCodingSessions: async () => structuredClone(backend.sessions),
  listSessionTitles: async () => backend.sessions.map(({ id }) =>
    ({ session_id: id, title: `Title of ${id}`, started_at: "2026-12-22T09:14:00Z" })),
  listSessionApprovals: async () => structuredClone(backend.approvals.filter((item) => item.state === "pending")),
  getSessionSnapshot: async (_p: string, id: string) => {
    if (!find(id)) throw Object.assign(new Error("This session is no longer available."), { code: "not_found" });
    const seq = String(backend.events.length);
    return {
      session: structuredClone(find(id)), approvals: structuredClone(backend.approvals),
      cursor: { log_id: "l", session_id: id, schema_version: 3, after_seq: seq, as_of_seq: seq },
    };
  },
  getSessionEvents: async (_p: string, cursor: SessionCursor, limit: number) => {
    const rest = backend.events.slice(Number(cursor.after_seq));
    const events = rest.slice(0, limit).filter((item) => item.session_id === cursor.session_id);
    const after = Math.min(backend.events.length, Number(cursor.after_seq) + limit);
    return {
      events, has_more: rest.length > limit,
      cursor: { ...cursor, after_seq: String(after), as_of_seq: String(backend.events.length) },
    };
  },
  getSessionPrompts: async () => ({ prompts: [], has_more: false }),
  resumeCodingSession: async (_p: string, id: string, _key: string, prompt: string) => {
    backend.resumes.push(prompt);
    Object.assign(find(id), backend.resumed);
    return structuredClone(find(id));
  },
  replySessionApproval: async (_p: string, _s: string, id: string, revision: number, _key: string, decision: string) => {
    backend.replied.push(id);
    backend.replies.push({ revision, decision });
    backend.approvals = backend.approvals.map((item) => item.id === id ? { ...item, state: "unavailable", detail: null } : item);
    backend.sessions[0].state = "running";
    return backend.reply;
  },
  onSessionDraft: async (notify: (draft: SessionDraft) => void) => {
    backend.listeners.add(notify);
    return () => { backend.listeners.delete(notify); };
  },
} }));

const session = (id: string, fields: Partial<CodingSession> = {}): CodingSession => ({
  id, project_id: "p", run_id: "r", provider: "claude", external_id: null, root: "\\\\?\\D:\\demo",
  grant_generation: "g", revision: 1, state: "idle", outcome: "succeeded", conversation_started: true, ...fields,
});
function record(payload: SessionEvent["payload"], fields: Partial<SessionEvent> = {}) {
  const seq = String(backend.events.length + 1);
  backend.events.push({
    id: `event-${seq}`, project_id: "p", session_id: "s", run_id: "r", seq, schema_version: 3,
    operation_id: null, causation_id: null, occurred_at: "2026-12-22T12:00:00Z", payload, ...fields,
  });
}
const say = (text: string) => record({ type: "output_added", text });
const detail: ApprovalDetail = {
  tool: "Edit", path: "a.txt", before: "old\n", after: "new\n", place: null, replace_all: false, creates_file: false, risks: [],
  expires_at: "2999-01-01T00:00:00Z",
};
const pending = (given: ApprovalDetail | null, id = "a"): SessionApproval => ({
  id, project_id: "p", session_id: "s", run_id: "r", revision: 3, provider_request_id: id,
  action: "Edit a file", resources: ["a.txt"], state: "pending", detail: given,
});

beforeEach(() => {
  vi.mocked(buildConversation).mockClear();
  Object.assign(backend, {
    sessions: [session("s")], approvals: [], events: [], generation: "g", outdated: false, unreadable: false,
    readiness: { state: "ready", version: "2.1.350", verified_version: "2.1.350", not_passed_on: [] }, checks: 0,
    resumes: [], resumed: null, reply: { status: "applied" }, replies: [], replied: [],
  });
  backend.listeners.clear();
  record({ type: "session_created" });
});
afterEach(cleanup);

function mount(sessionId = "s") {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}>
    <CodingSessions projectId="p" sessionId={sessionId} onOpenPlan={vi.fn()} />
  </QueryClientProvider>);
  return { changed: () => act(() => client.invalidateQueries()) };
}
const log = () => screen.getByRole("log");
const conversation = () => within(screen.getByRole("region", { name: "Conversation" }));
const loaded = (timeout = 1000) => waitFor(() => expect(log().getAttribute("aria-busy")).toBe("false"), { timeout });
const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
const hint = () => document.getElementById("session-message-hint")?.textContent;
const count = (text: string) => log().textContent!.split(text).length - 1;
const draft = (text: string, fields: Partial<SessionDraft> = {}) => act(() => {
  for (const notify of backend.listeners) notify({ session_id: "s", run_id: "r", message_id: "m1", text, ...fields });
});
async function running(timeout?: number) {
  Object.assign(backend.sessions[0], { state: "running", outcome: "none" });
  const view = mount();
  await loaded(timeout);
  await waitFor(() => expect(backend.listeners.size).toBe(1));
  return view;
}

// Who runs the session

it("names Claude everywhere and never shows simulation text for it", async () => {
  Object.assign(backend.sessions[0], { state: "awaiting_approval", outcome: "none" });
  backend.approvals = [pending(detail)];
  record({ type: "approval_asked", approval: pending(null) });
  mount();
  await loaded();
  await screen.findByRole("button", { name: "Approve once" });
  expect(log().textContent).toContain("Claude in D:\\demo");
  expect(conversation().getByText(/^Claude\. Every edit needs your approval/)).toBeTruthy();
  expect(document.querySelector(".conversation-kind")?.textContent).toBe("Claude");
  expect(document.querySelector(".approval-facts")?.textContent).toContain("AgentClaude");
  expect(within(screen.getByRole("list", { name: "Sessions" })).getByRole("button").textContent).toContain("Claude");
  expect(document.body.textContent).not.toMatch(/simulat|temporary file/i);
});

it("labels each session by its own provider, with its start time", async () => {
  backend.sessions = [session("s"), session("f", { provider: "fake" })];
  mount();
  await loaded();
  const names = within(screen.getByRole("list", { name: "Sessions" })).getAllByRole("button").map((item) => item.textContent);
  const started = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" })
    .format(new Date("2026-12-22T09:14:00Z"));
  expect(names).toEqual([`Title of sClaude · ${started}Finished`, `Title of fSimulation · ${started}Finished`]);
  const picker = screen.getByLabelText("Session") as HTMLSelectElement;
  expect([...picker.options].map((item) => item.text)).toEqual([
    `Title of s · Claude · ${started}`, `Title of f · Simulation · ${started}`]);
  await userEvent.selectOptions(picker, "f");
  await waitFor(() => expect(document.querySelector(".conversation-kind")?.textContent).toBe("Simulation"));
});

it.each([
  ["succeeded", "idle", "Finished"], ["denied", "idle", "Finished, denied"], ["refused", "idle", "Finished, some edits refused"], ["failed", "idle", "Failed"],
  ["unknown", "interrupted", cannotTell], ["unknown", "unknown", cannotTell], ["none", "idle", cannotTell],
  ["cancelled", "interrupted", "Stopped"],
] as const)("labels the outcome %s of %s as %s", async (outcome, state, label) => {
  Object.assign(backend.sessions[0], { state, outcome });
  mount();
  await loaded();
  expect(document.querySelector(".conversation-heading .session-state")?.textContent).toBe(label);
});

// Text that is still being written

it("shows a draft, replaces it with the stored message, and shows it only once", async () => {
  const { changed } = await running();
  draft("Hello, I am");
  expect(log().textContent).toContain("Hello, I am");
  draft("Hello, I am reading.");
  expect(count("Hello, I am")).toBe(1);
  say("Hello, I am reading.");
  await changed();
  await waitFor(() => expect(log().querySelector(".message-draft")).toBeNull());
  expect(count("Hello, I am reading.")).toBe(1);
  // Held back by the pacing, so it arrives after the message that it belongs to.
  draft("Hello, I am read");
  expect(count("Hello, I am read")).toBe(1);
  draft("Next message", { message_id: "m2" });
  expect(count("Next message")).toBe(1);
});

it("recognizes a long message that was stored in parts", async () => {
  const { changed } = await running();
  const text = "é".repeat(8000) + "the rest";
  draft(text);
  expect(log().querySelector(".message-draft")).not.toBeNull();
  say("é".repeat(8000));
  say("the rest");
  await changed();
  await waitFor(() => expect(log().querySelector(".message-draft")).toBeNull());
  expect(count("the rest")).toBe(1);
});

it("draws a draft as text", async () => {
  await running();
  draft("<b>bold</b> **stars**");
  expect(log().querySelector(".message-draft p")?.textContent).toBe("<b>bold</b> **stars**");
  expect(log().querySelector("b")).toBeNull();
});

it("removes the draft when the run ends, also one that arrives later", async () => {
  const { changed } = await running();
  draft("Unfinished");
  expect(count("Unfinished")).toBe(1);
  Object.assign(backend.sessions[0], { state: "interrupted", outcome: "cancelled" });
  record({ type: "state_changed", state: "interrupted", outcome: "cancelled" });
  await changed();
  await screen.findByText("Run stopped");
  expect(count("Unfinished")).toBe(0);
  draft("Unfinished and late");
  expect(count("Unfinished")).toBe(0);
  // The next run must not bring it back.
  Object.assign(backend.sessions[0], { state: "running", outcome: "none", run_id: "r2" });
  record({ type: "state_changed", state: "starting", outcome: "none" }, { run_id: "r2" });
  await changed();
  await screen.findByText("Session continued");
  expect(count("Unfinished")).toBe(0);
});

it("ignores drafts of other sessions and runs, and drops them on a switch", async () => {
  backend.sessions.push(session("other", { state: "running", outcome: "none" }));
  await running();
  draft("Foreign", { session_id: "other" });
  draft("Older run", { run_id: "r0" });
  expect(count("Foreign") + count("Older run")).toBe(0);
  draft("Mine");
  // A late one of an older run does not hide it.
  draft("Older run", { run_id: "r0" });
  expect(count("Mine")).toBe(1);
  await userEvent.selectOptions(screen.getByLabelText("Session"), "other");
  await loaded();
  expect(count("Mine")).toBe(0);
  await userEvent.selectOptions(screen.getByLabelText("Session"), "s");
  await loaded();
  expect(count("Mine")).toBe(0);
  await waitFor(() => expect(backend.listeners.size).toBe(1));
});

it("announces finished messages but not drafts", async () => {
  say("Stored");
  await running();
  draft("Being written");
  const live = (text: string) => screen.getByText(text).closest("[aria-live], [role=log]")!;
  expect(live("Being written").getAttribute("aria-live")).toBe("off");
  expect(live("Stored")).toBe(log());
});

it("follows a growing draft only while the reader is at the end", async () => {
  await running();
  const area = log();
  let height = 1000;
  Object.defineProperties(area, { scrollHeight: { get: () => height }, clientHeight: { get: () => 200 } });
  height = 1100;
  draft("One");
  expect(area.scrollTop).toBe(1100);
  area.scrollTop = 300;
  act(() => { area.dispatchEvent(new Event("scroll")); });
  height = 1200;
  draft("One two");
  expect(area.scrollTop).toBe(300);
});

it("draws at most 200 items of 5,000 events, and a draft does not build them again", async () => {
  for (let index = 1; index < 5000; index += 1) say(`Message ${index}`);
  const { changed } = await running(20_000);
  expect(screen.getByText("Message 4999")).toBeTruthy();
  expect(log().querySelectorAll(".message-reply").length).toBeLessThanOrEqual(200);
  await changed();
  const built = vi.mocked(buildConversation).mock.calls.length;
  draft("A draft");
  expect(count("A draft")).toBe(1);
  draft("A draft goes on");
  expect(vi.mocked(buildConversation).mock.calls.length).toBe(built);
}, 40_000);

// Approvals

it("offers approval only once the snapshot brings the whole change", async () => {
  Object.assign(backend.sessions[0], { state: "awaiting_approval", outcome: "none" });
  backend.approvals = [pending(null)];
  record({ type: "approval_asked", approval: pending(null) });
  const { changed } = mount();
  await screen.findByRole("button", { name: "Approve once" });
  await loaded();
  expect(button("Approve once").disabled).toBe(true);
  expect(button("Deny").disabled).toBe(false);
  backend.approvals = [pending(detail)];
  await changed();
  await waitFor(() => expect(button("Approve once").disabled).toBe(false));
  await userEvent.click(await approveOnce());
  await waitFor(() => expect(backend.replies).toEqual([{ revision: 3, decision: "once" }]));
});

it.each([
  ["expired", /the request had expired\. Nothing was approved/, /expired without a decision/],
  ["connection_lost", /the run was ending\. Nothing was approved/, /connection lost/],
  ["check_failed", /couldn't confirm that Claude is still allowed in this project\. Nothing was approved/, /couldn't confirm that Claude is still allowed: Edit/],
  ["target_changed", /the file changed after it was shown\. Nothing was approved/, /the file changed: Edit/],
] as const)("never shows an answer that was not applied as approved: %s", async (reason, message, note) => {
  Object.assign(backend.sessions[0], { state: "awaiting_approval", outcome: "none" });
  backend.approvals = [pending(detail)];
  record({ type: "approval_asked", approval: pending(null) });
  mount();
  await waitFor(() => expect(button("Approve once").disabled).toBe(false));
  backend.reply = { status: "not_applied", reason };
  record({ type: "approval_withdrawn", approval_id: "a", reason });
  await userEvent.click(await approveOnce());
  expect((await screen.findByRole("alert")).textContent).toMatch(message);
  expect(await screen.findByText(note)).toBeTruthy();
  expect(document.body.textContent).not.toMatch(/You approved/);
});

it("shows a tall request from its start, and follows again once it is answered", async () => {
  const tall = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(900);
  const top = vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockReturnValue(700);
  const { changed } = await running();
  const area = log();
  let height = 1000;
  Object.defineProperties(area, { scrollHeight: { get: () => height }, clientHeight: { get: () => 200 } });
  height = 1600;
  backend.sessions[0].state = "awaiting_approval";
  backend.approvals = [pending(detail)];
  record({ type: "approval_asked", approval: pending(null) });
  await changed();
  await screen.findByRole("button", { name: "Approve once" });
  await waitFor(() => expect(area.scrollTop).toBe(680));
  act(() => { area.dispatchEvent(new Event("scroll")); });
  // Something else that arrives does not move the text that is being read.
  height = 1700;
  record({ type: "usage_reported", input_tokens: 1, output_tokens: 1, cost_microusd: null } as SessionEvent["payload"]);
  await changed();
  await screen.findByText(/1 input and 1 output/);
  expect(area.scrollTop).toBe(680);
  height = 1100;
  backend.reply = { status: "denied" };
  record({ type: "approval_resolved", approval_id: "a", decision: "reject" });
  await userEvent.click(button("Deny"));
  await screen.findByText(/You denied this/);
  expect(area.scrollTop).toBe(1100);
  tall.mockRestore();
  top.mockRestore();
});

const approvals = () => screen.getAllByRole("button", { name: "Approve once" });
async function twoRequests() {
  Object.assign(backend.sessions[0], { state: "awaiting_approval", outcome: "none" });
  backend.approvals = [pending(detail), pending(detail, "b")];
  for (const item of backend.approvals) record({ type: "approval_asked", approval: { ...item, detail: null } });
  const view = mount();
  await approveOnce();
  await waitFor(() => expect(approvals().map(canApprove)).toEqual([true, true]));
  return view;
}

it("does not let a double-click approve the request that moves into place", async () => {
  await twoRequests();
  record({ type: "approval_resolved", approval_id: "a", decision: "once" });
  await userEvent.dblClick(approvals()[0]);
  await screen.findByText(/You approved this once/);
  await waitFor(() => expect(approvals()[0].matches(":disabled")).toBe(false));
  expect(approvals()).toHaveLength(1);
  fireEvent.click(approvals()[0], { detail: 1 });
  fireEvent.click(approvals()[0], { detail: 2 });
  expect(backend.replied).toEqual(["a"]);
  await userEvent.click(await approveOnce());
  await waitFor(() => expect(backend.replied).toEqual(["a", "b"]));
}, 10_000);

it("waits again when the request before it expires", async () => {
  const { changed } = await twoRequests();
  backend.approvals[0] = { ...backend.approvals[0], state: "unavailable", detail: null };
  record({ type: "approval_withdrawn", approval_id: "a", reason: "expired" });
  await changed();
  await screen.findByText(/expired without a decision/);
  expect(approvals().map(canApprove)).toEqual([false]);
  fireEvent.click(approvals()[0]);
  expect(backend.replied).toEqual([]);
  await userEvent.click(await approveOnce());
  await waitFor(() => expect(backend.replied).toEqual(["b"]));
}, 10_000);

it("does not send a message with an Enter that is still held down", async () => {
  mount();
  await waitFor(() => expect(hint()).toMatch(/Enter to send/));
  await userEvent.type(screen.getByLabelText("Message"), "Go on");
  fireEvent.keyDown(screen.getByLabelText("Message"), { key: "Enter", repeat: true });
  expect(button("Send").disabled).toBe(false);
  expect(backend.resumes).toEqual([]);
});

// The message box

const states = (fields: Partial<CodingSession>) => Object.assign(backend.sessions[0], fields);
it.each<[string, () => void, RegExp, boolean]>([
  ["running", () => states({ state: "running", outcome: "none" }), /send when this run finishes/, false],
  ["awaiting approval", () => states({ state: "awaiting_approval", outcome: "none" }), /Approve or deny the request above/, false],
  ["failed but resumable", () => states({ outcome: "failed" }), /The last run failed\. You can still continue/, true],
  ["unknown outcome", () => states({ state: "interrupted", outcome: "unknown" }), /can't tell whether the last run finished/, true],
  ["finished", () => undefined, /Enter to send/, true],
  ["consent withdrawn", () => { backend.generation = null; }, /Claude is off for this project.*can't be continued/, false],
  ["consent given again", () => { backend.generation = "g2"; }, /consent was given again.*can't be continued/i, false],
  ["terms changed", () => { backend.outdated = true; }, /What you agree to has changed\..*can't be continued/, false],
  ["CLI not ready", () => { backend.readiness = { ...backend.readiness, state: "not_signed_in" }; }, /isn't signed in/, false],
  ["gate closed", () => { backend.readiness = { ...backend.readiness, state: "gate_closed" }; }, /not available in this version/, false],
  ["conversation deleted", () => states({ state: "failed", outcome: "failed" }), /can't be continued/, false],
])("explains the message box and sends only when it can: %s", async (_name, arrange, text, sends) => {
  arrange();
  mount();
  await waitFor(() => expect(hint()).toMatch(text));
  await userEvent.type(screen.getByLabelText("Message"), "Go on{Enter}");
  if (sends) await waitFor(() => expect(backend.resumes).toEqual(["Go on"]));
  else expect(backend.resumes).toEqual([]);
});

it("offers a new session when this one can never be continued", async () => {
  states({ state: "failed", outcome: "failed" });
  record({ type: "error_reported", message: "This conversation can't be continued. Start a new session." });
  record({ type: "state_changed", state: "failed", outcome: "failed" });
  mount();
  await loaded();
  expect(screen.getByText(/This conversation can't be continued/)).toBeTruthy();
  await userEvent.click(button("Start a new session"));
  expect(await screen.findByRole("group", { name: "New session" })).toBeTruthy();
});

it("replaces an open conversation that expired by a plain notice", async () => {
  say("Old answer");
  const { changed } = mount();
  await screen.findByText("Old answer");
  backend.sessions = [];
  await changed();
  expect((await screen.findByText(/no longer in Devpulse/)).textContent).toContain("30 days");
  expect(screen.queryByText("Old answer")).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
  await userEvent.click(button("Start a new session"));
  expect(await screen.findByRole("group", { name: "New session" })).toBeTruthy();
});

it("starts the wait of a request again when an error moves it", async () => {
  states({ state: "awaiting_approval" });
  backend.approvals = [pending(detail)];
  const { changed } = mount();
  const approve = await screen.findByRole("button", { name: "Approve once" });
  await waitFor(() => expect(approve.getAttribute("aria-disabled")).toBeNull(), { timeout: 3000 });
  backend.unreadable = true;
  await changed();
  await screen.findByRole("alert");
  expect(approve.getAttribute("aria-disabled")).toBe("true");
});

it("checks Claude Code again on request and after a run that did not start", async () => {
  backend.readiness = { ...backend.readiness, state: "not_signed_in" };
  mount();
  await waitFor(() => expect(hint()).toMatch(/isn't signed in/));
  backend.readiness = { ...backend.readiness, state: "ready" };
  await userEvent.click(button("Check again"));
  await waitFor(() => expect(hint()).toMatch(/Enter to send/));
  expect(backend.checks).toBe(2);
  backend.resumed = { state: "idle", outcome: "failed" };
  backend.readiness = { ...backend.readiness, state: "version_not_verified", version: "2.2.0" };
  await userEvent.type(screen.getByLabelText("Message"), "Go on{Enter}");
  await waitFor(() => expect(hint()).toMatch(/2\.2\.0 hasn't been verified/));
  expect(button("Send").disabled).toBe(true);
});

it("does not look at Claude Code for a simulation or while a run is active", async () => {
  states({ provider: "fake" });
  mount();
  await waitFor(() => expect(hint()).toMatch(/Enter to send/));
  cleanup();
  states({ provider: "claude" });
  await running();
  expect(backend.checks).toBe(0);
});

it("hides the controls of the narrow layout beside the list, in the order the styles are loaded", async () => {
  const style = document.createElement("style");
  style.textContent = ["src/views/CodingSessions.css", "src/styles.css"].map((path) => readFileSync(path, "utf8"))
    .join("\n").replace(/@container[^{]*\{(?:[^{}]*\{[^{}]*\})*[^{}]*\}/g, "");
  document.head.append(style);
  try {
    mount();
    await loaded();
    expect(getComputedStyle(document.querySelector(".session-new")!).display).toBe("none");
    expect(getComputedStyle(document.querySelector(".session-picker")!).display).toBe("none");
  } finally {
    style.remove();
  }
});
