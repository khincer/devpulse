import { readFileSync } from "node:fs";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApprovalInbox } from "./ApprovalInbox";

const state = vi.hoisted(() => ({
  pending: true, changed: false, decision: "", keys: [] as string[], failure: null as Error | null,
  outcome: null as { status: string; reason?: string } | null,
}));
vi.mock("../desktop", () => ({ desktop: {
  listProjects: async () => [{ id: "p", name: "Staging API", root_path: "D:/api", trusted: true }],
  listSessionApprovals: async () => state.pending ? [{
    id: "a", project_id: "p", session_id: "s", run_id: "r", revision: state.changed ? 2 : 1,
    action: "Example inspection", resources: ["example.txt"], state: "pending",
  }] : [],
  replySessionApproval: async (_p: string, _s: string, _a: string, _r: number, key: string, decision: string) => {
    state.keys.push(key);
    const failure = state.failure;
    state.failure = null;
    if (failure) throw failure;
    state.decision = decision;
    state.pending = false;
    return state.outcome ?? { status: decision === "once" ? "applied" : "denied" };
  },
} }));
beforeEach(() => {
  Object.assign(state, { pending: true, changed: false, decision: "", keys: [], failure: null, outcome: null });
});
afterEach(cleanup);

function mount() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><ApprovalInbox onOpenSession={() => undefined} /></QueryClientProvider>);
}

it("requires an explicit once decision and removes the resolved request", async () => {
  mount();
  await userEvent.click(await screen.findByRole("button", { name: "Approve once" }));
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
  await userEvent.click(await screen.findByRole("button", { name: "Approve once" }));
  await screen.findByText("Lost response");
  await userEvent.click(screen.getByRole("button", { name: "Approve once" }));
  await screen.findByText("No approvals pending.");
  expect(state.keys).toHaveLength(2);
  expect(state.keys[0]).toBe(state.keys[1]);
});

it("does not reuse an approval key for the opposite decision", async () => {
  state.failure = new Error("Lost response");
  mount();
  await userEvent.click(await screen.findByRole("button", { name: "Approve once" }));
  await screen.findByText("Lost response");
  await userEvent.click(screen.getByRole("button", { name: "Deny" }));
  await screen.findByText("No approvals pending.");
  expect(state.keys[0]).not.toBe(state.keys[1]);
});

it.each([
  ["expired", "Your answer was not applied because the request had expired. Nothing was approved."],
  ["connection_lost", "Your answer was not applied because the run was ending. Nothing was approved."],
  ["target_changed", "Your answer was not applied because the file changed after it was shown. Nothing was approved."],
])("says that an answer was not applied: %s", async (reason, message) => {
  state.outcome = { status: "not_applied", reason };
  mount();
  await userEvent.click(await screen.findByRole("button", { name: "Approve once" }));
  expect((await screen.findByRole("alert")).textContent).toContain(message);
  expect(await screen.findByText("No approvals pending.")).toBeTruthy();
});

it.each(["Approve once", "Deny"])("shows no error when the answer was passed on: %s", async (name) => {
  mount();
  await userEvent.click(await screen.findByRole("button", { name }));
  await screen.findByText("No approvals pending.");
  expect(screen.queryByRole("alert")).toBeNull();
});

it("names the project that owns the request", async () => {
  mount();
  expect(await screen.findByText(/Project: Staging API/)).toBeTruthy();
});

it("shows spaces in a request exactly as they would be applied", async () => {
  const style = document.createElement("style");
  style.textContent = readFileSync("src/views/CodingSessions.css", "utf8");
  document.head.append(style);
  try {
    mount();
    const line = await screen.findByText("example.txt");
    expect(line.className).toBe("approval-resource");
    expect(getComputedStyle(line).whiteSpace).toBe("pre-wrap");
    expect(getComputedStyle(line).overflowWrap).toBe("anywhere");
  } finally {
    style.remove();
  }
});
