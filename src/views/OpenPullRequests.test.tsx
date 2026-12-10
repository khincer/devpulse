import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { OpenPullRequests, type PullRequestPage } from "./OpenPullRequests";

const project = { id: "p", root_path: "C:\\work\\project", trusted: true };
const pr = {
  number: 31,
  title: "Add contributor guide",
  author: "octocat",
  is_draft: true,
  head: "fork-docs",
  base: "main",
  head_sha: "a".repeat(40),
  url: "https://github.com/example/project/pull/31",
  review_required: true,
  viewer_review_requested: true,
};
const cursor = { repository: "example/project", viewer: "viewer", after: "page2" };

function mount(
  load: (...args: [string, typeof cursor | null]) => Promise<PullRequestPage>,
  select = vi.fn(),
  trusted = true,
  open = vi.fn().mockResolvedValue(undefined),
) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <section aria-label="Git graph">Local history</section>
      <OpenPullRequests
        project={{ ...project, trusted }}
        load={load}
        open={open}
        visibleCommitIds={new Set([pr.head_sha])}
        onSelectCommit={select}
      />
    </QueryClientProvider>,
  );
}

afterEach(cleanup);

describe("OpenPullRequests", () => {
  it("renders independent review badges, a draft, and only exact graph matches", async () => {
    const select = vi.fn();
    const open = vi.fn().mockResolvedValue(undefined);
    mount(async () => ({
      pull_requests: [pr, {
        ...pr, number: 32, title: "Another PR", is_draft: false, head_sha: "b".repeat(40),
        review_required: null, viewer_review_requested: false, url: "https://github.com/example/project/pull/32",
      }],
      next_cursor: null,
      unavailable: null,
    }), select, true, open);

    const first = (await screen.findByRole("button", { name: /Add contributor guide/ })).closest("li")!;
    expect(within(first).getByText("Review required")).toBeTruthy();
    expect(within(first).getByText("Your review requested")).toBeTruthy();
    expect(within(first).getByText("Draft")).toBeTruthy();
    expect(within(first).getByText("fork-docs")).toBeTruthy();
    await userEvent.click(within(first).getByRole("button", { name: "Show commit for PR #31" }));
    expect(select).toHaveBeenCalledWith(pr.head_sha);
    await userEvent.click(within(first).getByRole("button", { name: /Add contributor guide/ }));
    expect(open).toHaveBeenCalledWith(project.id, pr.number, pr.url);

    const second = screen.getByRole("button", { name: /Another PR/ }).closest("li")!;
    expect(within(second).queryByRole("button", { name: /Show commit/ })).toBeNull();
    expect(within(second).queryByText("Your review requested")).toBeNull();
    expect(within(second).getByText("Review requirement unavailable")).toBeTruthy();
  });

  it("loads subsequent pages with their cursor and keeps earlier entries", async () => {
    const load = vi.fn()
      .mockResolvedValueOnce({ pull_requests: [pr], next_cursor: cursor, unavailable: null })
      .mockResolvedValueOnce({
        pull_requests: [{ ...pr, number: 36, title: "Older PR", url: "https://github.com/example/project/pull/36" }],
        next_cursor: null,
        unavailable: null,
      });
    mount(load);
    await userEvent.click(await screen.findByRole("button", { name: "Load more pull requests" }));
    expect(load.mock.calls).toEqual([["p", null], ["p", cursor]]);
    expect(await screen.findByRole("button", { name: /Older PR/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /Add contributor guide/ })).toBeTruthy();
  });

  it("hides stale account results when a continuation expires", async () => {
    const load = vi.fn()
      .mockResolvedValueOnce({ pull_requests: [pr], next_cursor: cursor, unavailable: null })
      .mockResolvedValueOnce({ pull_requests: [], next_cursor: null, unavailable: "stale_cursor" });
    mount(load);
    await userEvent.click(await screen.findByRole("button", { name: "Load more pull requests" }));
    expect(await screen.findByText("The GitHub account or repository changed. Reload the list.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Add contributor guide/ })).toBeNull();
    expect(screen.getByRole("region", { name: "Git graph" })).toBeTruthy();
  });

  it("keeps local history visible when GitHub is unconfigured, and makes no untrusted reads", async () => {
    const load = vi.fn().mockResolvedValue({ pull_requests: [], next_cursor: null, unavailable: "not_configured" });
    mount(load, undefined, false);
    expect(screen.getByText("Trust the project folder to view pull requests.")).toBeTruthy();
    expect(load).not.toHaveBeenCalled();
    cleanup();
    mount(load);
    expect(await screen.findByText("No GitHub origin is configured for this project.")).toBeTruthy();
    expect(screen.getByRole("region", { name: "Git graph" })).toBeTruthy();
  });

  it("does not turn a hostile URL into a navigation target", async () => {
    mount(async () => ({
      pull_requests: [{ ...pr, url: "https://github.com.bad.example/example/project/pull/31" }],
      next_cursor: null,
      unavailable: null,
    }));
    expect(await screen.findByText(/Add contributor guide/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Add contributor guide/ })).toBeNull();
  });
});
