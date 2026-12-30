import { act, cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ApprovalDetail, SessionApproval, SessionProviderKind } from "../desktop";
import { ApprovalRequest } from "./ApprovalDetail";

const now = new Date("2026-12-30T12:00:00Z");
const detail: ApprovalDetail = {
  tool: "Edit", path: "src/login.ts", before: "const a = 1;\n", after: "const a = 2;\n", replace_all: false,
  creates_file: false, risks: [], expires_at: "2026-12-30T12:25:00Z",
};
const approval = (change: Partial<ApprovalDetail> | null = {}, fields: Partial<SessionApproval> = {}): SessionApproval => ({
  id: "a", project_id: "p", session_id: "s", run_id: "r", revision: 1, provider_request_id: "q",
  action: "Edit a file", resources: [change?.path ?? detail.path], state: "pending",
  detail: change && { ...detail, ...change }, ...fields,
});

beforeEach(() => { vi.useFakeTimers({ now, toFake: ["Date", "setInterval", "clearInterval"] }); });
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const reply = vi.fn();
function show(item: SessionApproval, provider: SessionProviderKind | undefined = "claude", busy = false) {
  reply.mockClear();
  return render(<ApprovalRequest approval={item} provider={provider} project="Demo" busy={busy} onReply={reply} />);
}
const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
const facts = () => Object.fromEntries([...document.querySelectorAll(".approval-facts > div")]
  .map((row) => [row.querySelector("dt")?.textContent, row.querySelector("dd")?.textContent]));
const region = (name: RegExp) => screen.getByRole("region", { name });
const lines = (name: RegExp) => [...region(name).querySelectorAll(".approval-line")].map((line) => line.textContent);

it("shows who asks, the tool, the project, the file, the time left and both texts", () => {
  show(approval());
  expect(facts()).toEqual({
    Agent: "Claude", Tool: "Edit", Project: "Demo", File: "src/login.ts", "Time left": "25 minutes",
  });
  expect(screen.getByRole("heading", { name: "Edit a file" })).toBeTruthy();
  expect(lines(/^Before/)).toEqual(["const a = 1;\n"]);
  expect(lines(/^After/)).toEqual(["const a = 2;\n"]);
  // Reachable with the keyboard, because a long text scrolls inside its box.
  expect(region(/^Before/).tabIndex).toBe(0);
  expect(region(/^After/).tabIndex).toBe(0);
  expect(document.body.textContent).not.toMatch(/simulat|temporary/i);
});

it.each([
  [{}, "Edits one place in this file."],
  [{ replace_all: true, risks: ["replaces_all_matches" as const] }, "Edits every matching place in this file."],
  [{ tool: "Write", risks: ["replaces_whole_file" as const] }, "Replaces the whole file."],
  [{ tool: "Write", before: null, creates_file: true }, "Creates this file. It doesn't exist yet."],
])("says what happens to the file: %o", (change, text) => {
  show(approval(change));
  expect(screen.getByText(text)).toBeTruthy();
});

it.each([
  ["runs_code", /can run as code/],
  ["replaces_whole_file", /only in the current file is lost/],
  ["replaces_all_matches", /Every place that matches/],
] as const)("explains the risk %s in words", (risk, text) => {
  show(approval({ risks: [risk] }));
  expect(within(screen.getByRole("list", { name: "Risks" })).getByText(text)).toBeTruthy();
});

it("says so when there is no text before or after", () => {
  show(approval({ tool: "Write", before: null, creates_file: true, after: "" }));
  expect(region(/^Before/).textContent).toBe("The file doesn't exist yet.");
  expect(region(/^After/).textContent).toBe("Nothing. The file will be empty.");
  cleanup();
  show(approval({ after: "" }));
  expect(region(/^After/).textContent).toBe("Nothing. The text above is removed.");
  cleanup();
  show(approval({ tool: "Write", before: "" }));
  expect(region(/^Before/).textContent).toBe("Nothing. The file is empty now.");
});

it("marks spaces at the end of a line and every tab, and explains the marks", () => {
  show(approval({ before: "key:  value  \n\tindented\n \t\n", after: "key:  value\n    indented\n\n" }));
  expect(lines(/^Before/)).toEqual(["key:  value··\n", "→\tindented\n", "·→\n"]);
  expect([...region(/^Before/).querySelectorAll(".approval-mark")].map((mark) => mark.textContent)).toEqual(["··", "→", "·→"]);
  expect(lines(/^After/)).toEqual(["key:  value\n", "    indented\n", "\n"]);
  expect(screen.getByText(/· is a space at the end of a line/)).toBeTruthy();
  expect(screen.getByText(/Spaces or tabs end lines 1 and 3/)).toBeTruthy();
});

it("tells real characters from marks and leaves the explanation out without marks", () => {
  show(approval({ before: "a · b →\n" }));
  expect(region(/^Before/).querySelector(".approval-mark")).toBeNull();
  expect(screen.queryByText(/is a space at the end of a line/)).toBeNull();
});

it("says how many lines there are and whether the last one ends", () => {
  show(approval({ before: "one\ntwo\n", after: "one\ntwo" }));
  expect(screen.getByText(/^2 lines, with a line break at the end/)).toBeTruthy();
  expect(screen.getByText(/^2 lines, without a line break at the end/)).toBeTruthy();
});

it("keeps every character of a very large change", () => {
  const before = Array.from({ length: 1500 }, (_, index) => `line ${index}`).join("\n");
  const after = "x".repeat(30_000);
  show(approval({ before, after }));
  expect(region(/^Before/).textContent).toBe(before);
  expect(region(/^After/).textContent).toBe(after);
  expect(screen.getByText(/^1,500 lines/)).toBeTruthy();
});

it("draws the change as text, never as markup", () => {
  show(approval({ after: "<img src=x onerror=alert(1)> **bold**" }));
  expect(document.querySelector("img, strong")).toBeNull();
  expect(lines(/^After/)).toEqual(["<img src=x onerror=alert(1)> **bold**"]);
});

it("cannot approve once the time is up, but can still deny", async () => {
  show(approval({ expires_at: "2026-12-30T12:01:05Z" }));
  expect(facts()["Time left"]).toBe("1 minute");
  act(() => { vi.advanceTimersByTime(35_000); });
  expect(facts()["Time left"]).toBe("30 seconds");
  expect(button("Approve once").disabled).toBe(false);
  act(() => { vi.advanceTimersByTime(30_000); });
  expect(facts()["Time left"]).toBe("None");
  expect(button("Approve once").disabled).toBe(true);
  const reason = document.getElementById(button("Approve once").getAttribute("aria-describedby") ?? "");
  expect(reason?.textContent).toBe("The time to approve this has run out. You can still deny it.");
  expect(button("Deny").disabled).toBe(false);
  button("Deny").click();
  expect(reply).toHaveBeenCalledWith(expect.objectContaining({ id: "a" }), "reject", button("Deny"));
});

it("checks the time again when it is clicked, because timers stop while the computer sleeps", () => {
  show(approval());
  vi.setSystemTime(new Date("2026-12-30T12:26:00Z"));
  act(() => button("Approve once").click());
  expect(reply).not.toHaveBeenCalled();
  expect(button("Approve once").disabled).toBe(true);
});

it("takes an unreadable time limit for one that has passed", () => {
  show(approval({ expires_at: "soon" }));
  expect(button("Approve once").disabled).toBe(true);
});

it("does not let Claude's request be approved before the whole change is there", () => {
  const { rerender } = show(approval(null));
  expect(button("Approve once").disabled).toBe(true);
  expect(button("Deny").disabled).toBe(false);
  expect(screen.getByText("Loading the full change. You can approve it once it is shown.")).toBeTruthy();
  expect(screen.getByText("src/login.ts")).toBeTruthy();
  rerender(<ApprovalRequest approval={approval()} provider="claude" project="Demo" busy={false} onReply={reply} />);
  expect(button("Approve once").disabled).toBe(false);
});

it("waits to know who asks before it offers approval", () => {
  // A default would take the place of `undefined`.
  render(<ApprovalRequest approval={approval()} provider={undefined} project="Demo" busy={false} onReply={reply} />);
  expect(button("Approve once").disabled).toBe(true);
  expect(button("Deny").disabled).toBe(false);
  expect(facts().Agent).toBe("Not known yet");
});

it("keeps the simulation's label, its exact resources and its approval without a detail", async () => {
  show(approval(null, { resources: ["a  b.txt"] }), "fake");
  expect(facts()).toEqual({ Agent: "Simulation", Project: "Demo" });
  expect(screen.getByText("Simulation. Approving edits only a private temporary file.")).toBeTruthy();
  expect(screen.getByText(/^a\s+b\.txt$/).className).toBe("approval-resource");
  button("Approve once").click();
  expect(reply).toHaveBeenCalledWith(expect.objectContaining({ id: "a", revision: 1 }), "once", button("Approve once"));
});

it("does not read the countdown or the whole text aloud when they change", () => {
  show(approval());
  const live = (element: Element) => element.closest("[aria-live]")?.getAttribute("aria-live");
  expect(live(screen.getByText("25 minutes"))).toBe("off");
  expect(live(region(/^After/))).toBe("off");
});

it("reaches every control in order with the keyboard", async () => {
  vi.useRealTimers();
  show(approval({ expires_at: new Date(Date.now() + 600_000).toISOString() }));
  const order = [];
  for (let step = 0; step < 4; step += 1) {
    await userEvent.tab();
    order.push(document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.textContent);
  }
  expect(order).toEqual(["Before: the text to replace", "After: the new text", "Deny", "Approve once"]);
});
