import { readFileSync } from "node:fs";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { approveOnce, canApprove } from "../approvalTesting";
import type { ApprovalDetail } from "../desktop";
import { ApprovalInbox } from "./ApprovalInbox";

const state = vi.hoisted(() => ({
  queue: ["a"], pause: null as Promise<void> | null, changed: false, decision: "", replied: [] as string[], keys: [] as string[], failure: null as Error | null,
  outcome: null as { status: string; reason?: string } | null,
  provider: "fake", detail: null as ApprovalDetail | null, sessions: null as Error | null,
}));
vi.mock("../desktop", () => ({ desktop: {
  listProjects: async () => [{ id: "p", name: "Staging API", root_path: "D:/api", trusted: true }],
  listSessionApprovals: async () => {
    await state.pause;
    return state.queue.map((id) => ({
    id, project_id: "p", session_id: "s", run_id: "r", revision: state.changed ? 2 : 1, detail: state.detail,
    action: "Example inspection", resources: ["example.txt"], state: "pending",
    }));
  },
  listCodingSessions: async () => {
    if (state.sessions) throw state.sessions;
    return [{ id: "s", project_id: "p", provider: state.provider }];
  },
  replySessionApproval: async (_p: string, _s: string, id: string, _r: number, key: string, decision: string) => {
    state.keys.push(key);
    const failure = state.failure;
    state.failure = null;
    if (failure) throw failure;
    state.decision = decision;
    state.replied.push(id);
    state.queue = state.queue.filter((item) => item !== id);
    return state.outcome ?? { status: decision === "once" ? "applied" : "denied" };
  },
} }));
beforeEach(() => {
  Object.assign(state, { queue: ["a"], pause: null, replied: [], changed: false, decision: "", keys: [], failure: null, outcome: null, provider: "fake", detail: null, sessions: null });
});
afterEach(cleanup);

function mount() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><ApprovalInbox onOpenSession={() => undefined} /></QueryClientProvider>);
  return client;
}

it("requires an explicit once decision and removes the resolved request", async () => {
  mount();
  await userEvent.click(await approveOnce());
  expect(await screen.findByText("No approvals pending.")).toBeTruthy();
  expect(state.decision).toBe("once");
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("heading", { name: "Approvals" })));
});

it("refuses a stale request instead of forwarding its decision", async () => {
  mount();
  const button = await screen.findByRole("button", { name: "Deny" });
  state.changed = true;
  await userEvent.click(button);
  expect(await screen.findByText("This approval changed. Review the current request.")).toBeTruthy();
  expect(state.decision).toBe("");
});

it("retains the approval operation key after a lost response", async () => {
  state.failure = new Error("Lost response");
  mount();
  await userEvent.click(await approveOnce());
  await screen.findByText("Lost response");
  await userEvent.click(await approveOnce());
  await screen.findByText("No approvals pending.");
  expect(state.keys).toHaveLength(2);
  expect(state.keys[0]).toBe(state.keys[1]);
});

it("does not reuse an approval key for the opposite decision", async () => {
  state.failure = new Error("Lost response");
  mount();
  await userEvent.click(await approveOnce());
  await screen.findByText("Lost response");
  await userEvent.click(screen.getByRole("button", { name: "Deny" }));
  await screen.findByText("No approvals pending.");
  expect(state.keys[0]).not.toBe(state.keys[1]);
});

it.each([
  ["expired", "Your answer was not applied because the request had expired. Nothing was approved."],
  ["connection_lost", "Your answer was not applied because the run was ending. Nothing was approved."],
  ["check_failed", "Your answer was not applied because Devpulse couldn't confirm that Claude is still allowed in this project. Nothing was approved."],
  ["target_changed", "Your answer was not applied because the file changed after it was shown. Nothing was approved."],
])("says that an answer was not applied: %s", async (reason, message) => {
  state.outcome = { status: "not_applied", reason };
  mount();
  await userEvent.click(await approveOnce());
  expect((await screen.findByRole("alert")).textContent).toContain(message);
  expect(await screen.findByText("No approvals pending.")).toBeTruthy();
});

it.each(["Approve once", "Deny"])("shows no error when the answer was passed on: %s", async (name) => {
  mount();
  await approveOnce();
  await userEvent.click(await screen.findByRole("button", { name }));
  await screen.findByText("No approvals pending.");
  expect(screen.queryByRole("alert")).toBeNull();
});

it("names the project that owns the request", async () => {
  mount();
  expect((await screen.findByText("Staging API")).previousElementSibling?.textContent).toBe("Project");
});

const change: ApprovalDetail = {
  tool: "Write", path: "example.txt", before: "old", after: "new", place: null, replace_all: false, creates_file: false,
  risks: ["replaces_whole_file"], expires_at: "2999-01-01T00:00:00Z",
};

it("shows a request of Claude in full, without any simulation text", async () => {
  Object.assign(state, { provider: "claude", detail: change });
  mount();
  await waitFor(() => expect((screen.getByRole("button", { name: "Approve once" }) as HTMLButtonElement).disabled).toBe(false));
  expect(screen.getByText("Claude")).toBeTruthy();
  expect(screen.getByRole("region", { name: /^Before/ }).textContent).toBe("old");
  expect(screen.getByRole("region", { name: /^After/ }).textContent).toBe("new");
  expect(document.body.textContent).not.toMatch(/simulat/i);
});

it("does not approve for an agent that it cannot name", async () => {
  Object.assign(state, { detail: change, sessions: new Error("Sessions could not be read.") });
  mount();
  expect((await screen.findByRole("alert")).textContent).toBe("Sessions could not be read.");
  expect((screen.getByRole("button", { name: "Approve once" }) as HTMLButtonElement).disabled).toBe(true);
  expect((screen.getByRole("button", { name: "Deny" }) as HTMLButtonElement).disabled).toBe(false);
});

it("shows spaces in a request exactly as they would be applied", async () => {
  const style = document.createElement("style");
  style.textContent = readFileSync("src/views/CodingSessions.css", "utf8");
  document.head.append(style);
  try {
    mount();
    const line = await screen.findByText("example.txt");
    expect(line.className).toBe("approval-resource");
    expect(getComputedStyle(line).whiteSpace).toBe("break-spaces");
    expect(getComputedStyle(line).overflowWrap).toBe("anywhere");
  } finally {
    style.remove();
  }
});

it("says so when an approval was taken for a denial", async () => {
  Object.assign(state, { outcome: { status: "denied" } });
  mount();
  await waitFor(() => expect((screen.getByRole("button", { name: "Approve once" }) as HTMLButtonElement).disabled).toBe(false));
  await userEvent.click(await approveOnce());
  expect((await screen.findByRole("alert")).textContent).toBe("The request was denied. Nothing was approved.");
});

const approvals = () => screen.getAllByRole("button", { name: "Approve once" });

it("does not let a double-click approve the request that moves into place", async () => {
  state.queue = ["a", "b"];
  mount();
  await approveOnce();
  await userEvent.dblClick(approvals()[0]);
  await waitFor(() => expect(approvals()).toHaveLength(1));
  await waitFor(() => expect(approvals()[0].matches(":disabled")).toBe(false));
  // The second click of a slow double-click.
  fireEvent.click(approvals()[0], { detail: 1 });
  fireEvent.click(approvals()[0], { detail: 2 });
  expect(state.replied).toEqual(["a"]);
  await userEvent.click(await approveOnce());
  await screen.findByText("No approvals pending.");
  expect(state.replied).toEqual(["a", "b"]);
}, 10_000);

it("waits again when the request before it goes away by itself", async () => {
  state.queue = ["a", "b"];
  const client = mount();
  await approveOnce();
  expect(canApprove(approvals()[1])).toBe(true);
  state.queue = ["b"];
  await act(() => client.invalidateQueries({ queryKey: ["session-approvals"] }));
  await waitFor(() => expect(approvals()).toHaveLength(1));
  expect(canApprove(approvals()[0])).toBe(false);
  fireEvent.click(approvals()[0]);
  expect(state.replied).toEqual([]);
  await userEvent.click(await approveOnce());
  await waitFor(() => expect(state.replied).toEqual(["b"]));
}, 10_000);

it("keeps its buttons usable while the list is read again in the background", async () => {
  const client = mount();
  await approveOnce();
  let release = () => {};
  state.pause = new Promise<void>((resolve) => { release = resolve; });
  act(() => { void client.invalidateQueries({ queryKey: ["session-approvals"] }); });
  await waitFor(() => expect(client.isFetching({ queryKey: ["session-approvals"] })).toBe(1));
  const actions = within(screen.getByRole("region", { name: "Pending approvals" }));
  expect((actions.getByRole("button", { name: "Deny" }) as HTMLButtonElement).disabled).toBe(false);
  expect(canApprove(actions.getByRole("button", { name: "Approve once" }))).toBe(true);
  state.pause = null;
  await act(async () => release());
});
