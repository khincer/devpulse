import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { GitHistory, type GitChanges, type GitHistoryPage } from "./GitHistory";

afterEach(cleanup);

const id = "0123456789abcdef0123456789abcdef01234567";
const parent = "abcdef0123456789abcdef0123456789abcdef01";
const first: GitHistoryPage = {
  commits: [{ id, parents: [parent], subject: "Add view", author: "Test", date: "2026-12-09T09:00:00Z", shallow: false }],
  head: id,
  branches: [{ name: "main", commit_id: id, remote: false }],
  next_cursor: { offset: 50, snapshot: "fixture" },
};
const changes: GitChanges = {
  status: { branch: "main", head: id, upstream: "origin/main", divergence_known: true, ahead: 1, behind: 0, staged: 0, unstaged: 1, untracked: 0, conflicted: 0 },
  files: [{ path: "README.md", original_path: null, index: null, worktree: "M", kind: "tracked" }],
  truncated: false,
};

function show(trusted = true) {
  const getHistory = vi.fn().mockResolvedValue(first);
  const getChanges = vi.fn().mockResolvedValue(changes);
  const getActivity = vi.fn().mockResolvedValue({ days: [{ date: "2026-12-28", commits: 3, complete: true }] });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}>
    <GitHistory project={{ id: "project", root_path: "D:/repo", trusted }} getHistory={getHistory} getChanges={getChanges}
      getActivity={getActivity}>
      {(ids) => <div>{ids.has(id) ? "PR commit is loaded" : "PR commit is not loaded"}</div>}
    </GitHistory>
  </QueryClientProvider>);
  return { getHistory, getChanges, getActivity };
}

describe("GitHistory", () => {
  it("counts commits again when Git is reloaded", async () => {
    const { getActivity } = show();
    expect(await screen.findByText("3 commits in 1 week, all authors")).toBeTruthy();
    getActivity.mockResolvedValue({ days: [{ date: "2026-12-28", commits: 4, complete: true }] });
    await userEvent.setup().click(screen.getByRole("button", { name: "Reload Git" }));
    expect(await screen.findByText("4 commits in 1 week, all authors")).toBeTruthy();
  });

  it("asks for the commit count after history and changes", async () => {
    const { getHistory, getChanges, getActivity } = show();
    await screen.findByText("3 commits in 1 week, all authors");
    const [count] = getActivity.mock.invocationCallOrder;
    expect(getHistory.mock.invocationCallOrder[0]).toBeLessThan(count);
    expect(getChanges.mock.invocationCallOrder[0]).toBeLessThan(count);
  });

  it("shows uncommitted paths separately and exposes parents with the keyboard", async () => {
    show();
    const user = userEvent.setup();
    const worktree = await screen.findByRole("region", { name: "Working tree" });
    expect(await within(worktree).findByText("README.md")).toBeTruthy();
    const commit = await screen.findByRole("button", { name: /Add view/ });
    commit.focus();
    await user.keyboard("{Enter}");
    expect(screen.getByText(parent)).toBeTruthy();
    expect(screen.getByText("PR commit is loaded")).toBeTruthy();
  });

  it("makes no reads before the selected folder is trusted", async () => {
    const { getHistory, getChanges, getActivity } = show(false);
    expect(screen.getByText(/Trust this folder/)).toBeTruthy();
    await new Promise((resolve) => setTimeout(resolve));
    expect(getActivity).not.toHaveBeenCalled();
    expect(getHistory).not.toHaveBeenCalled();
    expect(getChanges).not.toHaveBeenCalled();
  });
});

const day = 24 * 60 * 60 * 1000;
const at = (offset: number) => new Date(Date.now() - offset).toISOString();
const sha = (n: number) => String(n).repeat(40);
const timeline: GitHistoryPage = {
  commits: [
    { id: sha(1), parents: [sha(2)], subject: "Today work", author: "Kirk", date: at(0), shallow: false },
    { id: sha(2), parents: [sha(3)], subject: "Yesterday work", author: "Kirk", date: at(day), shallow: false },
    { id: sha(3), parents: [], subject: "Older work", author: "Kirk", date: at(10 * day), shallow: false },
  ],
  head: sha(1),
  branches: [
    { name: "main", commit_id: sha(1), remote: false },
    { name: "origin/main", commit_id: sha(1), remote: true },
    { name: "feat/x", commit_id: sha(1), remote: false },
  ],
  next_cursor: null,
};
const file = (path: string, over: Partial<GitChanges["files"][number]> = {}) =>
  ({ path, original_path: null, index: null, worktree: null, kind: "tracked" as const, ...over });

function showWith(history: GitHistoryPage, status: Partial<GitChanges["status"]>, files: GitChanges["files"]) {
  const getHistory = vi.fn().mockResolvedValue(history);
  const getChanges = vi.fn().mockResolvedValue({
    status: { ...changes.status, ...status }, files, truncated: false,
  } satisfies GitChanges);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}>
    <GitHistory project={{ id: "project", root_path: "D:/repo", trusted: true }} getHistory={getHistory} getChanges={getChanges}
      getActivity={vi.fn().mockResolvedValue({ days: [] })} />
  </QueryClientProvider>);
}

describe("GitHistory layout", () => {
  it("groups commits by day and keeps branch labels compact", async () => {
    showWith(timeline, {}, []);
    await screen.findByRole("button", { name: /Today work/ });
    const headings = screen.getAllByTestId("git-day").map((node) => node.textContent);
    expect(headings).toEqual(["Today", "Yesterday",
      new Intl.DateTimeFormat(undefined, { dateStyle: "medium" }).format(new Date(at(10 * day)))]);
    // HEAD plus three branch labels on one commit: two stay visible, the rest collapse.
    expect(screen.getByText("HEAD")).toBeTruthy();
    expect(screen.getByText("+2").getAttribute("title")).toMatch(/origin\/main.*feat\/x|feat\/x.*origin\/main/);
  });

  it("opens commit details directly under the selected commit", async () => {
    showWith(timeline, {}, []);
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: /Yesterday work/ }));
    const item = screen.getByRole("button", { name: /Yesterday work/ }).closest("li")!;
    const detail = within(item).getByRole("region", { name: "Commit details" });
    expect(within(detail).getByText("Kirk", { exact: false })).toBeTruthy();
    expect(within(detail).getByText(sha(3))).toBeTruthy();
    expect(screen.getAllByRole("region", { name: "Commit details" })).toHaveLength(1);
  });

  it("shows branch, tracking and divergence in a status strip with the reload action", async () => {
    showWith(timeline, { branch: "feat/catalog", upstream: "origin/feat/catalog", ahead: 56, behind: 0 }, []);
    const strip = await screen.findByRole("group", { name: "Branch status" });
    expect(await within(strip).findByText("feat/catalog")).toBeTruthy();
    expect(within(strip).getByText("origin/feat/catalog")).toBeTruthy();
    expect(within(strip).getByText(/56 ahead/)).toBeTruthy();
    expect(within(strip).getByText(/0 behind/)).toBeTruthy();
    expect(within(strip).getByRole("button", { name: "Reload Git" })).toBeTruthy();
  });

  it("groups working tree files with a status badge and lists a file in each stage it is in", async () => {
    showWith(timeline, { staged: 2, unstaged: 2, untracked: 1, conflicted: 1 }, [
      file("a.ts", { index: "A" }),
      file("b.ts", { index: "M", worktree: "M" }),
      file("c.ts", { worktree: "D" }),
      file("new.md", { kind: "untracked" }),
      file("merge.ts", { kind: "conflict" }),
    ]);
    const tree = await screen.findByRole("region", { name: "Working tree" });
    await within(tree).findByText("merge.ts");
    const groups = within(tree).getAllByRole("heading", { level: 3 }).map((node) => node.textContent);
    expect(groups).toEqual(["Conflicts 1", "Staged 2", "Unstaged 2", "Untracked 1"]);
    // b.ts has both staged and unstaged changes, so it appears twice.
    expect(within(tree).getAllByText("b.ts")).toHaveLength(2);
    expect(within(tree).getByLabelText("Deleted")).toBeTruthy();
    expect(within(tree).getByLabelText("Untracked")).toBeTruthy();
  });

  it("caps a long file list and reveals the rest on request", async () => {
    const many = Array.from({ length: 20 }, (_, index) => file(`docs/${index}.md`, { kind: "untracked" }));
    showWith(timeline, { untracked: 20 }, many);
    const user = userEvent.setup();
    const tree = await screen.findByRole("region", { name: "Working tree" });
    expect(await within(tree).findAllByText(/^docs\//)).toHaveLength(15);
    await user.click(within(tree).getByRole("button", { name: "Show 5 more" }));
    expect(within(tree).getAllByText(/^docs\//)).toHaveLength(20);
    expect(within(tree).queryByRole("button", { name: /Show \d+ more/ })).toBeNull();
  });
});

describe("GitHistory (original)", () => {
  it("makes no reads before the selected folder is trusted (original)", () => {
    const { getHistory, getChanges } = show(false);
    expect(screen.getByText(/Trust this folder/)).toBeTruthy();
    expect(getHistory).not.toHaveBeenCalled();
    expect(getChanges).not.toHaveBeenCalled();
  });
});
