import { useId } from "react";
import { useInfiniteQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import "./OpenPullRequests.css";

export type PullRequestCursor = {
  repository: string;
  viewer: string;
  after: string;
};

type PullRequestSummary = {
  number: number;
  title: string;
  author: string | null;
  is_draft: boolean;
  head: string;
  base: string;
  head_sha: string;
  url: string;
  review_required: boolean | null;
  viewer_review_requested: boolean | null;
};

type PullRequestUnavailable =
  | "not_configured"
  | "cli_not_found"
  | "auth_required"
  | "request_failed"
  | "invalid_response"
  | "timed_out"
  | "stale_cursor";

export type PullRequestPage = {
  pull_requests: PullRequestSummary[];
  next_cursor: PullRequestCursor | null;
  unavailable: PullRequestUnavailable | null;
};

type OpenPullRequestsProps = {
  project: { id: string; root_path: string; trusted: boolean };
  load: (projectId: string, cursor: PullRequestCursor | null) => Promise<PullRequestPage>;
  open: (projectId: string, number: number, expectedUrl: string) => Promise<void>;
  visibleCommitIds?: ReadonlySet<string>;
  onSelectCommit?: (id: string) => void;
};

const reasons: Record<PullRequestUnavailable, string> = {
  not_configured: "No GitHub origin is configured for this project.",
  cli_not_found: "Install GitHub CLI to view pull requests.",
  auth_required: "Sign in with GitHub CLI to view pull requests.",
  request_failed: "Could not load pull requests from GitHub.",
  invalid_response: "GitHub returned incomplete pull request data.",
  timed_out: "GitHub did not respond in time.",
  stale_cursor: "The GitHub account or repository changed. Reload the list.",
};

class PullRequestQueryError extends Error {
  constructor(readonly reason: PullRequestUnavailable) {
    super(reasons[reason]);
  }
}

function canonicalLink(pr: PullRequestSummary): boolean {
  const match = /^https:\/\/github\.com\/[a-z0-9-]+\/[a-z0-9_.-]+\/pull\/([1-9]\d*)$/i.exec(pr.url);
  return match?.[1] === String(pr.number);
}

function missingReviewStatus(pr: PullRequestSummary): string | null {
  if (pr.review_required == null) {
    return pr.viewer_review_requested == null ? "Review status unavailable" : "Review requirement unavailable";
  }
  return pr.viewer_review_requested == null ? "Your review request status unavailable" : null;
}

export function OpenPullRequests({
  project, load, open, visibleCommitIds, onSelectCommit,
}: OpenPullRequestsProps) {
  const title = useId();
  const client = useQueryClient();
  const queryKey = ["open-pull-requests", project.id, project.root_path] as const;
  const query = useInfiniteQuery({
    queryKey,
    queryFn: async ({ pageParam }) => {
      const page = await load(project.id, pageParam);
      if (page.unavailable) throw new PullRequestQueryError(page.unavailable);
      return page;
    },
    initialPageParam: null as PullRequestCursor | null,
    getNextPageParam: (page) => page.next_cursor ?? undefined,
    enabled: project.trusted,
    gcTime: 0,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const opener = useMutation({
    mutationFn: (pr: PullRequestSummary) => open(project.id, pr.number, pr.url),
  });
  const unavailable = query.error instanceof PullRequestQueryError ? query.error.reason : null;
  const discardRows = unavailable === "stale_cursor" || unavailable === "auth_required" || unavailable === "not_configured";
  const byNumber = new Map<number, PullRequestSummary>();
  if (project.trusted && !discardRows) {
    for (const page of query.data?.pages ?? []) {
      for (const pr of page.pull_requests) byNumber.set(pr.number, pr);
    }
  }
  const rows = [...byNumber.values()];

  return (
    <section className="panel open-pull-requests" aria-labelledby={title}>
      <div className="panel-heading">
        <h2 id={title}>Open pull requests</h2>
        {project.trusted && (
          <button type="button" className="button secondary" disabled={query.isFetching}
            onClick={() => void client.resetQueries({ queryKey, exact: true })}>
            Refresh pull requests
          </button>
        )}
      </div>
      {!project.trusted ? <p className="section-note">Trust the project folder to view pull requests.</p> : (
        <>
          {query.isPending && <p className="section-note" role="status">Loading pull requests…</p>}
          {query.isError && (
            <p className="section-note" role="status">
              {unavailable ? reasons[unavailable] : "Could not load pull requests."}
              {rows.length > 0 && " Showing previously loaded results."}
            </p>
          )}
          {query.isSuccess && rows.length === 0 && (
            <p className="section-note">No open pull requests.</p>
          )}
          {opener.isError && (
            <p className="section-note" role="status">Could not open the pull request. Refresh the list and try again.</p>
          )}
          {rows.length > 0 && (
            <ul className="open-pr-list">
              {rows.map((pr) => (
                <li key={pr.number} className="open-pr-row">
                  <div className="open-pr-heading">
                    {canonicalLink(pr) ? (
                      <button type="button" className="open-pr-link"
                        aria-label={`Open pull request #${pr.number}: ${pr.title} on GitHub`}
                        disabled={opener.isPending}
                        onClick={() => opener.mutate(pr)}>
                        <span>#{pr.number}</span> {pr.title}
                      </button>
                    ) : <strong>#{pr.number} {pr.title}</strong>}
                    <div className="open-pr-badges">
                      {pr.is_draft && <span className="open-pr-badge">Draft</span>}
                      {pr.review_required && <span className="open-pr-badge" data-kind="required">Review required</span>}
                      {pr.viewer_review_requested && <span className="open-pr-badge" data-kind="viewer">Your review requested</span>}
                    </div>
                  </div>
                  <div className="open-pr-meta">
                    <span>{pr.author ?? "Unknown author"}</span>
                    <span><code>{pr.head}</code> into <code>{pr.base}</code></span>
                    {missingReviewStatus(pr) && <span>{missingReviewStatus(pr)}</span>}
                    {onSelectCommit && visibleCommitIds?.has(pr.head_sha) && (
                      <button type="button" className="button secondary"
                        aria-label={`Show commit for PR #${pr.number}`}
                        onClick={() => onSelectCommit(pr.head_sha)}>
                        Show commit
                      </button>
                    )}
                  </div>
                </li>
              ))}
            </ul>
          )}
          {!discardRows && query.hasNextPage && (
            <div className="open-pr-pagination">
              <button type="button" className="button secondary"
                disabled={query.isFetching} onClick={() => void query.fetchNextPage()}>
                {query.isFetchingNextPage ? "Loading more…" : "Load more pull requests"}
              </button>
            </div>
          )}
        </>
      )}
    </section>
  );
}
