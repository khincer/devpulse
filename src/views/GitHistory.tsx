import { useId, useMemo, useRef, useState, type ReactNode } from "react";
import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import { ErrorNotice } from "../ui";
import { buildGitLanes, type GitLaneRow } from "./gitLanes";
import "./GitHistory.css";

export type GitHistoryCursor = { offset: number; snapshot: string };
export type GitCommit = {
  id: string;
  parents: string[];
  subject: string;
  author: string;
  date: string;
  shallow: boolean;
};
export type GitHistoryPage = {
  commits: GitCommit[];
  head: string | null;
  branches: { name: string; commit_id: string; remote: boolean }[];
  next_cursor: GitHistoryCursor | null;
};
export type GitChanges = {
  status: {
    head: string | null;
    branch: string | null;
    upstream: string | null;
    divergence_known: boolean;
    ahead: number;
    behind: number;
    staged: number;
    unstaged: number;
    untracked: number;
    conflicted: number;
  };
  files: {
    path: string;
    original_path: string | null;
    index: string | null;
    worktree: string | null;
    kind: "tracked" | "untracked" | "conflict";
  }[];
  truncated: boolean;
};

type GitHistoryProps = {
  project: { id: string; root_path: string; trusted: boolean };
  getHistory: (id: string, cursor: GitHistoryCursor | null) => Promise<GitHistoryPage>;
  getChanges: (id: string) => Promise<GitChanges>;
  children?: (loadedCommitIds: ReadonlySet<string>, onSelectCommit: (id: string) => void) => ReactNode;
};

const statusNames: Record<string, string> = {
  A: "Added", C: "Copied", D: "Deleted", M: "Modified", R: "Renamed", T: "Type changed", U: "Unmerged",
};
const short = (id: string) => id.slice(0, 8);
const laneSpacing = 14;
const rowHeight = 42;
const x = (lane: number) => (lane + 1) * laneSpacing;
const dates = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

function GraphRow({ row, width }: { row: GitLaneRow; width: number }) {
  const center = rowHeight / 2;
  return <svg aria-hidden="true" focusable="false" className="git-lanes" width={width} height={rowHeight}
    viewBox={`0 0 ${width} ${rowHeight}`} preserveAspectRatio="none">
    {row.incoming.map((lane) => <line
      key={lane} className="git-lane-line" data-lane={lane % 4}
      x1={x(lane)} y1={0} x2={x(lane)} y2={center} />)}
    {row.outgoing.map(({ from, to }) => <path
      key={`${from}:${to}`} className="git-lane-line" data-lane={to % 4}
      d={from === to
        ? `M${x(from)} ${center} V${rowHeight}`
        : `M${x(from)} ${center} C${x(from)} ${center + 11}, ${x(to)} ${center + 10}, ${x(to)} ${rowHeight}`} />)}
    {row.shallow ? <rect
      className="git-lane-node" data-lane={row.lane % 4}
      x={x(row.lane) - 4} y={center - 4} width={8} height={8} /> :
      <circle className="git-lane-node" data-lane={row.lane % 4}
        cx={x(row.lane)} cy={center} r={row.parents.length > 1 ? 5 : 4} />}
  </svg>;
}

function WorkingTree({ changes, pending, error }: { changes?: GitChanges; pending: boolean; error: Error | null }) {
  const heading = useId();
  return <section className="panel" aria-labelledby={heading}>
    <div className="panel-heading"><div>
      <h2 id={heading}>Uncommitted changes</h2>
      {changes && <p>{changes.status.branch ?? (changes.status.head ? "Detached HEAD" : "No commits yet")}
        {changes.status.upstream && ` · Tracking ${changes.status.upstream}`}
        {changes.status.divergence_known && ` · ${changes.status.ahead} ahead, ${changes.status.behind} behind`}
        {!changes.status.divergence_known && changes.status.upstream && " · Divergence unavailable"}</p>}
    </div></div>
    {pending && <p className="section-note" role="status">Reading the working tree…</p>}
    {error && <ErrorNotice error={error} />}
    {changes && (changes.files.length ? <>
      <p className="section-note git-status-totals">{changes.status.staged} staged · {changes.status.unstaged} unstaged · {changes.status.untracked} untracked · {changes.status.conflicted} conflicted</p>
      <ul className="git-change-list">
        {changes.files.map((file, index) => <li key={index}>
          <span className="git-file-path">{file.original_path && <><span>{file.original_path}</span>{" → "}</>}{file.path}</span>
          <span className="git-file-status">
            {file.kind === "untracked" ? "Untracked" : file.kind === "conflict" ? "Conflict" :
              [
                file.index && `Staged: ${statusNames[file.index] ?? file.index}`,
                file.worktree && `Unstaged: ${statusNames[file.worktree] ?? file.worktree}`,
              ].filter(Boolean).join(" · ")}
          </span>
        </li>)}
      </ul>
      {changes.truncated && <p className="section-note">Showing the first 200 changed paths. Counts include the full working tree.</p>}
    </> : <p className="section-note">Working tree is clean.</p>)}
  </section>;
}

export function GitHistory(props: GitHistoryProps) {
  const { project } = props;
  return <GitInspection key={JSON.stringify([project.id, project.root_path, project.trusted])} {...props} />;
}

function GitInspection({ project, getHistory, getChanges, children }: GitHistoryProps) {
  const client = useQueryClient();
  const heading = useId();
  const detail = useId();
  const buttons = useRef(new Map<string, HTMLButtonElement>());
  const [selected, setSelected] = useState<string | null>(null);
  const historyKey = ["git-history", project.id, project.root_path] as const;
  const changesKey = ["git-changes", project.id, project.root_path] as const;
  const history = useInfiniteQuery({
    queryKey: historyKey,
    enabled: project.trusted,
    queryFn: ({ pageParam }) => getHistory(project.id, pageParam),
    initialPageParam: null as GitHistoryCursor | null,
    getNextPageParam: (page) => page.next_cursor,
    refetchOnWindowFocus: false,
    retry: false,
  });
  const changes = useQuery({
    queryKey: changesKey,
    enabled: project.trusted,
    queryFn: () => getChanges(project.id),
    retry: false,
  });
  const commits = useMemo(() => history.data?.pages.flatMap((page) => page.commits) ?? [], [history.data]);
  const ids = useMemo(() => new Set(commits.map((commit) => commit.id)), [commits]);
  const rows = useMemo(() => buildGitLanes(commits), [commits]);
  const maximumLane = rows.reduce((maximum, row) => Math.max(
    maximum, row.lane, ...row.incoming, ...row.outgoing.map(({ to }) => to),
  ), 0);
  const laneWidth = x(maximumLane) + laneSpacing;
  const first = history.data?.pages[0];
  const branches = useMemo(() => {
    const byCommit = new Map<string, GitHistoryPage["branches"]>();
    for (const branch of first?.branches ?? []) {
      const labels = byCommit.get(branch.commit_id) ?? [];
      labels.push(branch);
      byCommit.set(branch.commit_id, labels);
    }
    return byCommit;
  }, [first]);
  const current = commits.find((commit) => commit.id === selected);

  function selectCommit(id: string) {
    const button = buttons.current.get(id);
    if (!button) return;
    setSelected(id);
    button.focus();
  }

  function reload() {
    setSelected(null);
    void client.resetQueries({ queryKey: historyKey, exact: true });
    void changes.refetch();
  }

  if (!project.trusted) {
    return <section className="panel" aria-labelledby={heading}>
      <div className="panel-heading"><h2 id={heading}>Git</h2></div>
      <p className="section-note">Trust this folder in Overview to inspect Git history and pull requests.</p>
    </section>;
  }

  return <div className="git-inspection">
    <WorkingTree changes={changes.data} pending={changes.isPending} error={changes.error} />
    <section className="panel" aria-labelledby={heading}>
      <div className="panel-heading">
        <div><h2 id={heading}>Commit graph</h2><p>Local and last-fetched remote-tracking branches.</p></div>
        <button type="button" className="button secondary" onClick={reload} disabled={history.isFetching}>Reload Git</button>
      </div>
      {history.isPending && <p className="section-note" role="status">Reading commit history…</p>}
      {history.error && <ErrorNotice error={history.error} />}
      {history.isSuccess && !commits.length && <p className="section-note">No commits yet.</p>}
      {current && <section className="git-commit-detail" aria-labelledby={detail}>
        <h3 id={detail}>Commit details</h3>
        <dl>
          <div><dt>Commit</dt><dd><code>{current.id}</code></dd></div>
          <div><dt>Author</dt><dd>{current.author} · <time dateTime={current.date}>{dates.format(new Date(current.date))}</time></dd></div>
          <div><dt>Parents</dt><dd>
            {current.parents.length
              ? <ul>{current.parents.map((parent) => <li key={parent}>
                {ids.has(parent)
                  ? <button type="button" className="git-parent-button" onClick={() => selectCommit(parent)}><code>{parent}</code></button>
                  : <code>{parent}</code>}
              </li>)}</ul>
              : "None (root commit)"}
            {current.shallow && <span>Earlier history is not available in this shallow clone.</span>}
          </dd></div>
        </dl>
      </section>}
      {commits.length > 0 && <div className="git-scroll">
        <ol aria-label="Commits" className="git-commit-list">
          {commits.map((commit, index) => <li key={commit.id}>
            <button type="button" className="git-commit" aria-pressed={selected === commit.id}
              ref={(button) => { if (button) buttons.current.set(commit.id, button); else buttons.current.delete(commit.id); }}
              onClick={() => setSelected(commit.id)}>
              <GraphRow width={laneWidth} row={rows[index]} />
              <span className="git-commit-copy">
                <span>{commit.subject || "(No subject)"}</span>
                <span className="git-commit-meta">
                  <code>{short(commit.id)}</code>
                  <span>{commit.author}</span>
                  <time dateTime={commit.date}>{dates.format(new Date(commit.date))}</time>
                  {commit.parents.length > 1 && <span>Merge</span>}
                  {commit.shallow && <span>Shallow boundary</span>}
                </span>
              </span>
              <span className="git-refs">
                {first?.head === commit.id && <span className="git-ref git-head">HEAD</span>}
                {branches.get(commit.id)?.map((branch) => <span
                  className="git-ref" key={`${branch.remote}:${branch.name}`}>{branch.name}</span>)}
              </span>
            </button>
          </li>)}
        </ol>
      </div>}
      {history.hasNextPage && <div className="git-graph-footer">
        <button type="button" className="button secondary"
          onClick={() => void history.fetchNextPage()}
          disabled={history.isFetching}>
          {history.isFetchingNextPage ? "Loading commits…" : "Load older commits"}
        </button>
      </div>}
    </section>
    {children?.(ids, selectCommit)}
  </div>;
}
