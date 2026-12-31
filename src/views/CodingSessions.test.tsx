import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { approveOnce } from "../approvalTesting";
import type { CodingSession, SessionApproval, SessionCursor, SessionEvent, SessionPrompt } from "../desktop";
import { CodingSessions } from "./CodingSessions";

const backend = vi.hoisted(() => ({
  sessions: [] as CodingSession[],
  titles: [] as { session_id: string; title: string }[],
  prompts: [] as SessionPrompt[],
  approvals: [] as SessionApproval[],
  events: [] as SessionEvent[],
  grant: true,
  snapshotSeq: null as number | null,
  logId: "l",
  pageFailures: [] as Error[],
  stuck: false,
  trailingPage: false,
  pageCalls: 0,
  promptCalls: [] as (string | null)[],
  actionFailure: null as Error | null,
  stops: [] as string[],
  resumes: [] as { key: string; prompt: string }[],
  replies: [] as { revision: number; decision: string }[],
  deletions: [] as string[],
  resuming: null as ((error: Error) => void) | null,
  holdResume: false,
}));
const find = (id: string) => {
  const found = backend.sessions.find((item) => item.id === id);
  if (!found) throw new Error("Session not found");
  return found;
};
const coded = (message: string, code: string) => Object.assign(new Error(message), { code });
vi.mock("../desktop", () => ({ desktop: {
  onSessionDraft: async () => () => undefined,
  listProjects: async () => [{ id: "p", name: "Demo", root_path: "D:/fixture", trusted: true }],
  getSessionGrant: async () => backend.grant ? { project_id: "p", generation: "g", root: "D:/fixture" } : null,
  listCodingSessions: async () => structuredClone(backend.sessions),
  listSessionTitles: async () => structuredClone(backend.titles),
  listSessionApprovals: async () => structuredClone(backend.approvals.filter((item) => item.state === "pending")),
  getSessionSnapshot: async (_p: string, id: string) => {
    const seq = String(backend.snapshotSeq ?? backend.events.length);
    return {
      session: structuredClone(find(id)),
      approvals: structuredClone(backend.approvals),
      cursor: { log_id: backend.logId, session_id: id, schema_version: 3, after_seq: seq, as_of_seq: seq },
    };
  },
  getSessionEvents: async (_p: string, cursor: SessionCursor, limit: number) => {
    backend.pageCalls += 1;
    const failure = backend.pageFailures.shift();
    if (failure) throw failure;
    if (cursor.log_id !== backend.logId) throw coded("Activity history changed.", "cursor_reset");
    if (backend.stuck && backend.pageCalls < 20) return { events: [], has_more: true, cursor };
    const high = String(backend.events.length);
    const rest = backend.events.filter((item) => item.session_id === cursor.session_id && Number(item.seq) > Number(cursor.after_seq));
    const events = rest.slice(0, limit);
    // Some pages end exactly at the last event and still announce another, empty one.
    const has_more = rest.length > limit || (backend.trailingPage && events.length > 0);
    return { events, has_more, cursor: { ...cursor, after_seq: has_more ? events[events.length - 1].seq : high, as_of_seq: high } };
  },
  getSessionPrompts: async (_p: string, _s: string, after: string | null) => {
    backend.promptCalls.push(after);
    const from = backend.prompts.findIndex((item) => item.operation_id === after) + 1;
    return { prompts: backend.prompts.slice(from, from + 1), has_more: backend.prompts.length > from + 1 };
  },
  replySessionApproval: async (_p: string, _s: string, id: string, revision: number, _key: string, decision: string) => {
    backend.replies.push({ revision, decision });
    const approval = backend.approvals.find((item) => item.id === id);
    if (approval) approval.state = "resolved";
    backend.sessions[0].state = "idle";
    return { status: decision === "once" ? "applied" : "denied" };
  },
  stopCodingSession: async (_p: string, _s: string, key: string) => {
    backend.stops.push(key);
    if (backend.actionFailure) throw backend.actionFailure;
    backend.resuming?.(coded("Session information is unavailable.", "unavailable"));
    backend.sessions[0].state = "interrupted";
  },
  deleteCodingSession: async (_p: string, id: string) => {
    backend.deletions.push(id);
    const known = backend.sessions.some((item) => item.id === id);
    if (backend.actionFailure instanceof Error && "code" in backend.actionFailure) throw backend.actionFailure;
    backend.sessions = backend.sessions.filter((item) => item.id !== id);
    backend.titles = backend.titles.filter((item) => item.session_id !== id);
    if (backend.actionFailure) throw backend.actionFailure;
    if (!known) throw coded("This session or request is no longer available.", "not_found");
  },
  resumeCodingSession: async (_p: string, _s: string, key: string, prompt: string) => {
    backend.resumes.push({ key, prompt });
    if (backend.actionFailure) throw backend.actionFailure;
    if (backend.holdResume) {
      Object.assign(backend.sessions[0], { state: "starting", run_id: "r2" });
      await new Promise((_resolve, reject) => { backend.resuming = reject; });
    }
    backend.sessions[0].state = "awaiting_approval";
  },
} }));

function record(payload: SessionEvent["payload"], operation_id: string | null = null) {
  const seq = String(backend.events.length + 1);
  backend.events.push({
    id: `event-${seq}`, project_id: "p", session_id: "s", run_id: "r", seq, schema_version: 3,
    operation_id, causation_id: null, occurred_at: "2026-12-22T12:00:00Z", payload,
  });
}
const say = (text: string) => record({ type: "output_added", text });
const session = (id: string, state: CodingSession["state"] = "idle"): CodingSession => ({
  id, project_id: "p", run_id: "r", provider: "fake", external_id: null, root: "D:/fixture",
  grant_generation: "g", revision: 1, state, outcome: "none", conversation_started: false,
});
const pending: SessionApproval = {
  id: "a", project_id: "p", session_id: "s", run_id: "r", revision: 3, provider_request_id: "q",
  action: "Edit a file", resources: ["a  b.txt"], state: "pending", detail: null,
};
beforeEach(() => {
  Object.assign(backend, {
    sessions: [session("s")], titles: [{ session_id: "s", title: "First\nprompt" }],
    prompts: [{ operation_id: "o1", run_id: "r", text: "First\nprompt" }], approvals: [], events: [], grant: true,
    snapshotSeq: null, logId: "l", pageFailures: [], stuck: false, trailingPage: false, pageCalls: 0, promptCalls: [], actionFailure: null, stops: [],
    resumes: [], replies: [], deletions: [], resuming: null, holdResume: false,
  });
  record({ type: "session_created" }, "o1");
});
afterEach(cleanup);

function mount(sessionId: string | undefined = "s") {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const onOpenPlan = vi.fn();
  render(<QueryClientProvider client={client}>
    <CodingSessions projectId="p" sessionId={sessionId} onOpenPlan={onOpenPlan} />
  </QueryClientProvider>);
  return { client, onOpenPlan, changed: () => act(() => client.invalidateQueries()) };
}
const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
const box = () => screen.getByLabelText("Message") as HTMLTextAreaElement;
const log = () => screen.getByRole("log");
const messages = () => [...log().querySelectorAll("ol > li")].map((item) =>
  [...item.childNodes].filter((node) => node.nodeName !== "TIME").map((node) => node.textContent).join(""));
const loaded = () => waitFor(() => expect(log().getAttribute("aria-busy")).toBe("false"));

it("explains how to begin when there are no sessions", async () => {
  Object.assign(backend, { sessions: [], titles: [] });
  const { onOpenPlan } = mount("");
  expect(await screen.findByText(/No sessions yet/)).toBeTruthy();
  expect(screen.getByText(/edits nothing until you approve it/)).toBeTruthy();
  await userEvent.click(button("Open Plan"));
  expect(onOpenPlan).toHaveBeenCalled();
});

it("shows a session as a conversation without being asked to load it", async () => {
  say("Reply one");
  record({ type: "state_changed", state: "starting", outcome: "none" }, "o2");
  say("Reply two");
  backend.prompts.push({ operation_id: "o2", run_id: "r", text: "Second" });
  mount();
  await loaded();
  expect(messages()).toEqual([
    "Simulation in D:/fixture", "You: First\nprompt", "Agent: Reply one", "You: Second", "Agent: Reply two"]);
  expect(backend.promptCalls).toEqual([null, "o1"]);
});

it("names sessions by their first prompt, newest first, and falls back to the ID", async () => {
  backend.sessions = [session("a"), session("s"), session("z")];
  backend.titles = [{ session_id: "z", title: "Newest" }, { session_id: "s", title: "Older" }];
  mount("");
  const list = await screen.findByRole("list", { name: "Sessions" });
  const names = within(list).getAllByRole("button").map((item) => item.querySelector("span")?.textContent);
  expect(names).toEqual(["Newest", "Older", "a"]);
  expect(within(list).getByRole("button", { pressed: true }).textContent).toContain("Newest");
  const picker = screen.getByLabelText("Session") as HTMLSelectElement;
  expect([...picker.options].map((item) => item.text)).toEqual(["Newest · Simulation", "Older · Simulation", "a · Simulation"]);
});

it("keeps the selected session, its draft and focus when another session appears", async () => {
  const { changed } = mount("");
  await loaded();
  await userEvent.type(box(), "Half a thought");
  backend.sessions.push(session("n"));
  backend.titles.unshift({ session_id: "n", title: "New" });
  say("Arrived");
  await changed();
  await screen.findByText("Arrived");
  expect(screen.getByRole("button", { pressed: true }).textContent).toContain("First");
  expect(box().value).toBe("Half a thought");
  expect(document.activeElement).toBe(box());
  await userEvent.selectOptions(screen.getByLabelText("Session"), "n");
  expect(document.activeElement).toBe(screen.getByLabelText("Session"));
  expect(box().value).toBe("");
  await userEvent.selectOptions(screen.getByLabelText("Session"), "s");
  expect(box().value).toBe("Half a thought");
});

it("applies activity newer than the snapshot to the displayed state", async () => {
  backend.sessions[0].state = "awaiting_approval";
  backend.snapshotSeq = 1;
  record({ type: "state_changed", state: "idle", outcome: "succeeded" });
  mount();
  await loaded();
  expect(within(screen.getByRole("region", { name: "Conversation" })).getByText("Finished")).toBeTruthy();
});

it("reads long sessions a page at a time and renders the latest messages first", async () => {
  for (let index = 1; index <= 250; index += 1) say(`Message ${index}`);
  mount();
  await screen.findByText("Message 250");
  expect(backend.pageCalls).toBe(3);
  expect(screen.queryByText("Message 1")).toBeNull();
  await userEvent.click(button("Show earlier messages"));
  expect(screen.getByText("Message 1")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Show earlier messages" })).toBeNull();
});

it("keeps messages after a failed page and continues on retry", async () => {
  say("Before");
  const { changed } = mount();
  await screen.findByText("Before");
  say("After");
  backend.pageFailures = [new Error("Temporarily unavailable")];
  await changed();
  await screen.findByText("Temporarily unavailable");
  expect(screen.getByText("Before")).toBeTruthy();
  const calls = backend.pageCalls;
  await userEvent.click(button("Retry"));
  await screen.findByText("After");
  expect(backend.pageCalls).toBe(calls + 1);
  expect(screen.queryByRole("alert")).toBeNull();
});

it("reloads after a cursor reset without losing the draft", async () => {
  say("Old log");
  const { changed } = mount();
  await screen.findByText("Old log");
  await userEvent.type(box(), "Draft");
  backend.logId = "l2";
  backend.events.pop();
  say("New log");
  await changed();
  await screen.findByText("New log");
  expect(screen.queryByText("Old log")).toBeNull();
  expect(box().value).toBe("Draft");
  expect(screen.queryByRole("alert")).toBeNull();
});

it("stops reloading when the cursor keeps being reset", async () => {
  backend.pageFailures = Array.from({ length: 9 }, () => coded("Activity history changed.", "cursor_reset"));
  mount();
  await screen.findByText("Activity history changed.");
  expect(backend.pageCalls).toBe(2);
});

it("stops and offers a retry when a page does not move forward", async () => {
  say("Reply one");
  backend.stuck = true;
  mount();
  await screen.findByRole("button", { name: "Retry" });
  expect(backend.pageCalls).toBe(1);
  backend.stuck = false;
  await userEvent.click(button("Retry"));
  expect(await screen.findByText("Reply one")).toBeTruthy();
});

it("finishes without a retry when the last page is empty and the session is caught up", async () => {
  for (let index = 0; index < 99; index += 1) say(`Reply ${index}`);
  backend.trailingPage = true;
  mount();
  await screen.findByText("Reply 98");
  await loaded();
  expect(backend.pageCalls).toBe(2);
  expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
});

it("follows new messages only while the reader is at the bottom", async () => {
  const { changed } = mount();
  await loaded();
  const area = log();
  let height = 1000;
  Object.defineProperties(area, { scrollHeight: { get: () => height }, clientHeight: { get: () => 200 } });
  area.scrollTop = 800;
  fireEvent.scroll(area);
  height = 1100;
  say("Followed");
  await changed();
  await screen.findByText("Followed");
  expect(area.scrollTop).toBe(1100);
  area.scrollTop = 300;
  fireEvent.scroll(area);
  height = 1200;
  say("Not followed");
  await changed();
  await screen.findByText("Not followed");
  expect(area.scrollTop).toBe(300);
});

it("sends on Enter, adds a line on Shift+Enter, and does neither while composing", async () => {
  mount();
  await loaded();
  await userEvent.type(box(), "One{Shift>}{Enter}{/Shift}Two");
  expect(box().value).toBe("One\nTwo");
  expect(backend.resumes).toHaveLength(0);
  expect(fireEvent.keyDown(box(), { key: "Enter", isComposing: true })).toBe(false);
  expect(fireEvent.keyDown(box(), { key: "Enter", keyCode: 229 })).toBe(false);
  expect(backend.resumes).toHaveLength(0);
  await userEvent.type(box(), "{Enter}");
  await waitFor(() => expect(box().value).toBe(""));
  expect(backend.resumes.map((item) => item.prompt)).toEqual(["One\nTwo"]);
  expect(document.activeElement).toBe(box());
});

it("allows drafting during a run but sends only once it settles", async () => {
  backend.sessions[0].state = "running";
  const { changed } = mount();
  await loaded();
  expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
  await userEvent.type(box(), "Next{Enter}");
  expect(box().value).toBe("Next");
  expect(backend.resumes).toHaveLength(0);
  expect(screen.getByText("Working…")).toBeTruthy();
  backend.sessions[0].state = "idle";
  await changed();
  await userEvent.click(await screen.findByRole("button", { name: "Send" }));
  await waitFor(() => expect(backend.resumes).toHaveLength(1));
});

it("does not send without consent, for a failed session, or over the length limit", async () => {
  backend.grant = false;
  const { changed } = mount();
  await loaded();
  await userEvent.type(box(), "Go{Enter}");
  expect(await screen.findByText(/Simulated sessions are off/)).toBeTruthy();
  expect(button("Send").disabled).toBe(true);
  backend.grant = true;
  backend.sessions[0].state = "failed";
  await changed();
  await screen.findByText(/can't be continued/);
  expect(button("Send").disabled).toBe(true);
  backend.sessions[0].state = "idle";
  await changed();
  await waitFor(() => expect(button("Send").disabled).toBe(false));
  fireEvent.change(box(), { target: { value: "x".repeat(8001) } });
  expect(screen.getByText(/at most 8,000 characters/)).toBeTruthy();
  expect(button("Send").disabled).toBe(true);
  expect(backend.resumes).toHaveLength(0);
});

it("keeps the message and its key after a lost response", async () => {
  mount();
  await loaded();
  backend.actionFailure = new Error("Lost response");
  await userEvent.type(box(), "Go{Enter}");
  await screen.findByText("Lost response");
  expect(box().value).toBe("Go");
  backend.actionFailure = null;
  await userEvent.type(box(), "{Enter}");
  await waitFor(() => expect(box().value).toBe(""));
  expect(backend.resumes[1].key).toBe(backend.resumes[0].key);
});

it("answers an approval in the conversation with the revision that was read", async () => {
  backend.sessions[0].state = "awaiting_approval";
  backend.approvals = [structuredClone(pending)];
  record({ type: "approval_asked", approval: pending });
  mount();
  await loaded();
  expect(within(log()).getByText(/^a\s+b\.txt$/).className).toBe("approval-resource");
  await userEvent.click(await approveOnce());
  await waitFor(() => expect(screen.queryByRole("button", { name: "Approve once" })).toBeNull());
  expect(backend.replies).toEqual([{ revision: 3, decision: "once" }]);
  await waitFor(() => expect(document.activeElement).toBe(box()));
});

it("refuses to answer an approval that changed", async () => {
  backend.sessions[0].state = "awaiting_approval";
  backend.approvals = [structuredClone(pending)];
  record({ type: "approval_asked", approval: pending });
  mount();
  await loaded();
  backend.approvals[0].revision = 4;
  await userEvent.click(button("Deny"));
  await screen.findByText("This approval changed. Review the current request.");
  expect(backend.replies).toEqual([]);
});

it("retains the stop key after a lost response and replaces it after a conflict", async () => {
  backend.sessions[0].state = "running";
  mount();
  await loaded();
  backend.actionFailure = new Error("Lost response");
  await userEvent.click(button("Stop session"));
  await screen.findByText("Lost response");
  backend.actionFailure = coded("Changed", "conflict");
  await userEvent.click(button("Stop session"));
  await screen.findByText("Changed");
  backend.actionFailure = null;
  await userEvent.click(button("Stop session"));
  await screen.findByRole("button", { name: "Send" });
  expect(backend.stops[1]).toBe(backend.stops[0]);
  expect(backend.stops[2]).not.toBe(backend.stops[0]);
  await waitFor(() => expect(document.activeElement).toBe(box()));
});

it("stops a session while its resume is still pending, without reporting a failure", async () => {
  backend.sessions[0].state = "interrupted";
  backend.holdResume = true;
  const { changed } = mount();
  await loaded();
  await userEvent.type(box(), "Continue{Enter}");
  expect(button("Send").disabled).toBe(true);
  await changed();
  await userEvent.click(await screen.findByRole("button", { name: "Stop session" }));
  await screen.findByText("You stopped this run before it finished starting.");
  expect(await screen.findByRole("button", { name: "Send" })).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
  expect(backend.stops).toHaveLength(1);
});

it("keeps the session picker usable when a session cannot be read", async () => {
  backend.sessions = [session("s")];
  mount("missing");
  await screen.findByRole("button", { name: "Retry" });
  const picker = screen.getByLabelText("Session") as HTMLSelectElement;
  expect(picker.value).toBe("missing");
  await userEvent.selectOptions(picker, "s");
  await loaded();
});

it("reads the consent of the session's own provider", async () => {
  const { client } = mount();
  await waitFor(() => expect(client.getQueryData(["session-grant", "p", "fake"])).toMatchObject({ generation: "g" }));
});

async function askToDelete() {
  await userEvent.click(await screen.findByRole("button", { name: "Session actions" }));
  await userEvent.click(screen.getByRole("menuitem", { name: "Delete session" }));
  return screen.getByRole("dialog", { name: "Delete this session?" });
}
const confirmDeletion = (dialog: HTMLElement) =>
  userEvent.click(within(dialog).getByRole("button", { name: "Delete session" }));

it("deletes a session only after saying what stays, and moves on to the next one", async () => {
  backend.sessions = [{ ...session("s"), provider: "claude" }, session("t"), session("u")];
  backend.titles = [{ session_id: "t", title: "Newest" }, ...backend.titles, { session_id: "u", title: "Oldest" }];
  mount();
  await loaded();
  const dialog = await askToDelete();
  expect(within(dialog).getByText("First prompt")).toBeTruthy();
  expect(dialog.textContent).toContain("Claude Code keeps its own copy on this computer");
  expect(dialog.textContent).toContain("Edits you approved stay in your project");
  expect(dialog.textContent).not.toMatch(/erase|permanent|everywhere/i);
  // The answer that changes nothing comes first.
  expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(backend.deletions).toEqual([]);
  await confirmDeletion(dialog);

  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(backend.deletions).toEqual(["s"]);
  expect(screen.getByRole("heading", { level: 2 }).textContent).toBe("Oldest");
  const choices = within(screen.getByRole("list", { name: "Sessions" })).getAllByRole("button");
  expect(choices.map((choice) => choice.title)).toEqual(["Newest", "Oldest"]);
  expect(document.activeElement).toBe(screen.getByRole("region", { name: "Conversation" }));
});

it("offers a new session after the last one was deleted", async () => {
  const { client } = mount();
  await loaded();
  const dialog = await askToDelete();
  // The simulation has no copy anywhere else, and never touched the project.
  expect(dialog.textContent).not.toMatch(/Claude|project/);
  await confirmDeletion(dialog);
  await screen.findByText(/No sessions yet/);
  expect(document.activeElement).toBe(button("New session"));
  expect(client.getQueryData(["session-snapshot", "p", "s"])).toBeUndefined();
});

it("deletes nothing when the user cancels", async () => {
  mount();
  await loaded();
  let dialog = await askToDelete();
  await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(document.activeElement).toBe(button("Session actions"));
  dialog = await askToDelete();
  fireEvent(dialog, new Event("cancel", { cancelable: true }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(document.activeElement).toBe(button("Session actions"));
  expect(backend.deletions).toEqual([]);
});

it("takes a repeated deletion for done after a lost response", async () => {
  backend.sessions.push(session("t"));
  mount();
  await loaded();
  const dialog = await askToDelete();
  backend.actionFailure = new Error("Lost response");
  await confirmDeletion(dialog);
  await within(dialog).findByText("Lost response");
  await waitFor(() => expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Delete session" })));
  backend.actionFailure = null;
  await confirmDeletion(dialog);
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(backend.deletions).toEqual(["s", "s"]);
  expect(screen.getByRole("heading", { level: 2 }).textContent).toBe("t");
});

it("keeps a session that became active before it could be deleted", async () => {
  mount();
  await loaded();
  const dialog = await askToDelete();
  backend.actionFailure = coded("This item changed.", "conflict");
  await confirmDeletion(dialog);
  await within(dialog).findByText("This session is active again. Stop it before you delete it.");
  expect(backend.sessions).toHaveLength(1);
});

it("keeps saying why a session was not deleted once it is shown as active", async () => {
  const { changed } = mount();
  await loaded();
  const dialog = await askToDelete();
  backend.actionFailure = coded("This item changed.", "conflict");
  await confirmDeletion(dialog);
  const text = "This session is active again. Stop it before you delete it.";
  await within(dialog).findByText(text);
  backend.sessions[0].state = "running";
  await changed();
  await waitFor(() => expect(screen.queryByRole("button", { name: "Session actions" })).toBeNull());
  expect(within(dialog).getByText(text)).toBeTruthy();
  await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

it.each(["starting", "running", "awaiting_approval", "unknown"] as const)("does not offer to delete a session that is %s", async (state) => {
  backend.sessions[0].state = state;
  mount();
  await loaded();
  expect(screen.queryByRole("button", { name: "Session actions" })).toBeNull();
});
