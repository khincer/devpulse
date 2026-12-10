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
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}>
    <GitHistory project={{ id: "project", root_path: "D:/repo", trusted }} getHistory={getHistory} getChanges={getChanges}>
      {(ids) => <div>{ids.has(id) ? "PR commit is loaded" : "PR commit is not loaded"}</div>}
    </GitHistory>
  </QueryClientProvider>);
  return { getHistory, getChanges };
}

describe("GitHistory", () => {
  it("shows uncommitted paths separately and exposes parents with the keyboard", async () => {
    show();
    const user = userEvent.setup();
    const worktree = await screen.findByRole("region", { name: "Uncommitted changes" });
    expect(await within(worktree).findByText("README.md")).toBeTruthy();
    const commit = await screen.findByRole("button", { name: /Add view/ });
    commit.focus();
    await user.keyboard("{Enter}");
    expect(screen.getByText(parent)).toBeTruthy();
    expect(screen.getByText("PR commit is loaded")).toBeTruthy();
  });

  it("makes no reads before the selected folder is trusted", () => {
    const { getHistory, getChanges } = show(false);
    expect(screen.getByText(/Trust this folder/)).toBeTruthy();
    expect(getHistory).not.toHaveBeenCalled();
    expect(getChanges).not.toHaveBeenCalled();
  });
});
