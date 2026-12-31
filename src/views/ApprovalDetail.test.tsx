import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { readFileSync } from "node:fs";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { canApprove } from "../approvalTesting";
import type { ApprovalDetail, SessionApproval, SessionProviderKind } from "../desktop";
import { ApprovalRequest } from "./ApprovalDetail";

const now = new Date("2026-12-30T12:00:00Z");
const detail: ApprovalDetail = {
  tool: "Edit", path: "src/login.ts", before: "const a = 1;\n", after: "const a = 2;\n", replace_all: false,
  place: { line: 41, matches: 1, around: null },
  creates_file: false, risks: [], expires_at: "2026-12-30T12:25:00Z",
};
const approval = (change: Partial<ApprovalDetail> | null = {}, fields: Partial<SessionApproval> = {}): SessionApproval => ({
  id: "a", project_id: "p", session_id: "s", run_id: "r", revision: 1, provider_request_id: "q",
  action: "Edit a file", resources: [change?.path ?? detail.path], state: "pending",
  detail: change && { ...detail, ...change }, ...fields,
});

beforeEach(() => { vi.useFakeTimers({ now, toFake: ["Date", "setInterval", "clearInterval", "setTimeout", "clearTimeout"] }); });
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const reply = vi.fn();
function show(item: SessionApproval, provider: SessionProviderKind | undefined = "claude", busy = false) {
  reply.mockClear();
  return render(<ApprovalRequest approval={item} provider={provider} project="Demo" queue="a" busy={busy} onReply={reply} />);
}
const wait = (time = 1000) => act(() => { vi.advanceTimersByTime(time); });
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

/** The first number that the style draws beside the lines of a text. */
const firstLine = (name: RegExp) => Number(region(name).style.counterReset.split(" ")[1]) + 1;

it("shows where an edit is and what stays unchanged around it", () => {
  const around = { above: "function a() {\n  if (b) {\n    return ", below: ";\n  }\n" };
  show(approval({ before: "one\n+ two", after: "three", place: { line: 41, matches: 1, around } }));
  expect(screen.getAllByRole("region").map((item) => item.getAttribute("aria-label"))).toEqual([
    "Unchanged: just above", "Before: the text to replace", "After: the new text", "Unchanged: just below",
  ]);
  expect(region(/just above/).textContent).toBe(around.above);
  expect(region(/just below/).textContent).toBe(around.below);
  expect([/just above/, /^Before/, /^After/, /just below/].map(firstLine)).toEqual([39, 41, 41, 42]);
  expect(screen.getAllByText(/^Stays as it is/)).toHaveLength(2);
  expect(screen.queryByText(/can't show the unchanged text/)).toBeNull();
});

it("says so when the text around an edit is missing", () => {
  show(approval());
  expect(screen.getByText(/can't show the unchanged text around this change exactly/)).toBeTruthy();
  cleanup();
  show(approval({ place: { line: 1, matches: 1, around: { above: "", below: "" } } }));
  expect(screen.queryByRole("region", { name: /Unchanged/ })).toBeNull();
  expect(screen.getByText(/begins at the start of the file. Nothing follows it/)).toBeTruthy();
  cleanup();
  show(approval({ tool: "Write", place: null }));
  expect(firstLine(/^Before/)).toBe(1);
  expect(screen.queryByText(/unchanged text|start of the file/)).toBeNull();
});

it("says how many places match and which one is shown", () => {
  show(approval({ replace_all: true, place: { line: 3, matches: 12, around: { above: "a\n", below: "" } } }));
  expect(screen.getByText("12 places match. The line numbers and the unchanged text are those of the first one.")).toBeTruthy();
});

it("follows the rules of the change in the text around it", () => {
  show(approval({ place: { line: 2, matches: 1, around: { above: "\tx  \n", below: "\u05d0" } } }));
  expect(marks(/just above/)).toEqual(["Tab", "2 spaces at the end of the line"]);
  expect(screen.getByText(/Spaces or tabs end line 1/)).toBeTruthy();
  expect(screen.getByText(/· is a space at the end of a line/)).toBeTruthy();
  expect(screen.getByText(reordered)).toBeTruthy();
});

it("does not let a file without that risk look harmless", () => {
  const neutral = "Your tools may still run this file.";
  show(approval({ risks: ["replaces_whole_file"] }));
  expect(within(screen.getByRole("list", { name: "Risks" })).queryByText(neutral)).toBeNull();
  expect(screen.getByText(neutral)).toBeTruthy();
  cleanup();
  show(approval({ risks: ["runs_code"] }));
  expect(screen.queryByText(neutral)).toBeNull();
  cleanup();
  show(approval(null), "fake");
  expect(screen.queryByText(neutral)).toBeNull();
});

it("says so when there is no text before or after", () => {
  show(approval({ tool: "Write", before: null, creates_file: true, after: "" }));
  expect(region(/^Before/).textContent).toBe("The file doesn't exist yet.");
  expect(region(/^After/).textContent).toBe("Nothing. The file will be empty.");
  cleanup();
  show(approval({ after: "" }));
  expect(region(/^After/).textContent).toBe("Nothing. The text to replace is removed.");
  cleanup();
  show(approval({ tool: "Write", before: "" }));
  expect(region(/^Before/).textContent).toBe("Nothing. The file is empty now.");
});

const marks = (name: RegExp) => [...region(name).querySelectorAll('.approval-mark[role="img"]')]
  .map((mark) => mark.getAttribute("aria-label"));

it("marks spaces at the end of a line and every tab, and explains the marks", () => {
  const before = "key:  value  \n\tindented\n \t\n\t\t";
  show(approval({ before, after: "key:  value\n    indented\n\n" }));
  // Selecting and copying gives the real text, without the marks.
  expect(region(/^Before/).textContent).toBe(before);
  expect(marks(/^Before/)).toEqual([
    "2 spaces at the end of the line", "Tab", "1 space and 1 tab at the end of the line", "2 tabs at the end of the line",
  ]);
  expect(lines(/^After/)).toEqual(["key:  value\n", "    indented\n", "\n"]);
  expect(marks(/^After/)).toEqual([]);
  expect(screen.getByText(/· is a space at the end of a line/)).toBeTruthy();
  expect(screen.getByText(/Spaces or tabs end lines 41, 43, and 44/)).toBeTruthy();
});

it("copies the exact text, with the last line break that a browser would leave out", () => {
  show(approval({ before: "a  \n\tb\n\n" }));
  const copy = (range: (range: Range) => void) => {
    const selection = getSelection()!;
    selection.removeAllRanges();
    const selected = document.createRange();
    range(selected);
    selection.addRange(selected);
    const setData = vi.fn();
    const area = region(/^Before/);
    const taken = !fireEvent.copy(area, { clipboardData: { setData } });
    return [taken, ...setData.mock.calls.flat()];
  };
  expect(copy((range) => range.selectNodeContents(region(/^Before/)))).toEqual([true, "text/plain", "a  \n\tb\n\n"]);
  // A selection that goes on outside is left to the browser.
  expect(copy((range) => range.selectNodeContents(document.body))).toEqual([false]);
});

it("shows a very long run of spaces without getting stuck", () => {
  // Work that grows with the square of the length would take minutes here.
  const before = `a${" ".repeat(300_000)}b\n`;
  show(approval({ before }));
  expect(region(/^Before/).textContent).toBe(before);
  expect(marks(/^Before/)).toEqual([]);
});

const reordered = /right-to-left letters/;
it.each([
  ["path", { path: "src/\u05d0.ts" }], ["before", { before: "f(\"\u05d0\", 100, 5, \"\u05d1\")" }], ["after", { after: "\u0627\u0628" }],
])("says how right-to-left letters are shown in the %s", (_name, change) => {
  show(approval(change));
  expect(screen.getByText(reordered)).toBeTruthy();
});

it("does not mention right-to-left letters without any", () => {
  show(approval({ after: "caf\u00e9 \u65e5\u672c \ud83d\ude00" }));
  expect(screen.queryByText(reordered)).toBeNull();
});

it("shows the path and both texts in the order of the file, with every space", () => {
  const style = document.createElement("style");
  style.textContent = readFileSync("src/views/CodingSessions.css", "utf8");
  document.head.append(style);
  try {
    show(approval());
    for (const element of [screen.getByText("src/login.ts"), ...document.querySelectorAll(".approval-line")]) {
      const { direction, unicodeBidi } = getComputedStyle(element);
      expect([direction, unicodeBidi]).toEqual(["ltr", "bidi-override"]);
    }
    expect(getComputedStyle(region(/^Before/)).whiteSpace).toBe("break-spaces");
  } finally {
    style.remove();
  }
});

it("approves only a second after the request appeared, without losing focus", () => {
  show(approval());
  const approve = button("Approve once");
  approve.focus();
  expect(canApprove(approve)).toBe(false);
  expect(approve.disabled).toBe(false);
  wait(999);
  approve.click();
  expect(reply).not.toHaveBeenCalled();
  wait(1);
  expect(canApprove(approve)).toBe(true);
  expect(document.activeElement).toBe(approve);
  approve.click();
  expect(reply).toHaveBeenCalledOnce();
});

it("starts the wait again when the requests on screen change or an answer ends", () => {
  const props = { approval: approval(), provider: "claude" as const, project: "Demo", onReply: reply };
  const { rerender } = render(<ApprovalRequest {...props} queue="x a" busy={false} />);
  wait();
  expect(canApprove(button("Approve once"))).toBe(true);
  rerender(<ApprovalRequest {...props} queue="a" busy={false} />);
  expect(canApprove(button("Approve once"))).toBe(false);
  wait();
  expect(canApprove(button("Approve once"))).toBe(true);
  rerender(<ApprovalRequest {...props} queue="a" busy />);
  rerender(<ApprovalRequest {...props} queue="a" busy={false} />);
  expect(canApprove(button("Approve once"))).toBe(false);
});

it.each(["Approve once", "Deny"])("ignores repeated clicks and a held key on %s", (name) => {
  show(approval());
  wait();
  fireEvent.click(button(name), { detail: 2 });
  expect(reply).not.toHaveBeenCalled();
  // A cancelled key press does not click.
  expect(fireEvent.keyDown(button(name), { key: "Enter", repeat: true })).toBe(false);
  expect(fireEvent.keyDown(button(name), { key: " ", repeat: true })).toBe(false);
  expect(fireEvent.keyDown(button(name), { key: "Enter" })).toBe(true);
  expect(fireEvent.keyDown(button(name), { key: "Tab", repeat: true })).toBe(true);
});

it.each([
  ["pointer", () => fireEvent.pointerDown(button("Approve once"))],
  ["key", () => fireEvent.keyDown(button("Approve once"), { key: " " })],
])("ignores a %s press that began before the wait was over", (_name, press) => {
  show(approval());
  press();
  wait();
  fireEvent.click(button("Approve once"));
  expect(reply).not.toHaveBeenCalled();
  press();
  fireEvent.click(button("Approve once"));
  expect(reply).toHaveBeenCalledOnce();
});

it.each([
  ["pointer", () => fireEvent.pointerDown(button("Approve once")), () => fireEvent.pointerUp(document.body)],
  ["key", () => fireEvent.keyDown(button("Approve once"), { key: "Tab" }), () => fireEvent.keyUp(document.body, { key: "Tab" })],
])("takes a click without a press after an early %s press that clicked nothing", (_name, press, end) => {
  show(approval());
  press();
  end();
  wait();
  button("Approve once").click();
  expect(reply).toHaveBeenCalledOnce();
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
  wait();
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
  rerender(<ApprovalRequest approval={approval()} provider="claude" project="Demo" queue="a" busy={false} onReply={reply} />);
  expect(button("Approve once").disabled).toBe(false);
});

it("waits to know who asks before it offers approval", () => {
  // A default would take the place of `undefined`.
  render(<ApprovalRequest approval={approval()} provider={undefined} project="Demo" queue="a" busy={false} onReply={reply} />);
  expect(button("Approve once").disabled).toBe(true);
  expect(button("Deny").disabled).toBe(false);
  expect(facts().Agent).toBe("Not known yet");
});

it("keeps the simulation's label, its exact resources and its approval without a detail", async () => {
  show(approval(null, { resources: ["a  b.txt"] }), "fake");
  expect(facts()).toEqual({ Agent: "Simulation", Project: "Demo" });
  expect(screen.getByText("Simulation. Approving edits only a private temporary file.")).toBeTruthy();
  expect(screen.getByText(/^a\s+b\.txt$/).className).toBe("approval-resource");
  wait();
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
