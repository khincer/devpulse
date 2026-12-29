import { useId, useMemo, useRef, useState, type ReactNode } from "react";
import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import { ErrorNotice } from "../ui";
import type { GitCommitActivity } from "../bindings";
import { CommitActivity, commitActivityKey, useCommitActivity } from "./CommitActivity";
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
  getActivity: (id: string) => Promise<GitCommitActivity>;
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
const dayFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
const timeFormat = new Intl.DateTimeFormat(undefined, { timeStyle: "short" });
const FILE_LIMIT = 15;
const REF_LIMIT = 2;

const dayKey = (date: Date) => `${date.getFullYear()}-${date.getMonth()}-${date.getDate()}`;

/** "Today" and "Yesterday" read faster than a date; older days fall back to one. */
function dayLabel(iso: string, now = new Date()): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "Unknown date";
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (dayKey(date) === dayKey(now)) return "Today";
  if (dayKey(date) === dayKey(yesterday)) return "Yesterday";
  return dayFormat.format(date);
}

type FileGroup = { title: string; files: GitChanges["files"] };

/** A file with both staged and unstaged changes appears in both groups, matching the counts. */
function groupFiles(files: GitChanges["files"]): FileGroup[] {
  const groups: FileGroup[] = [
    { title: "Conflicts", files: files.filter((file) => file.kind === "conflict") },
    { title: "Staged", files: files.filter((file) => file.kind === "tracked" && file.index) },
    { title: "Unstaged", files: files.filter((file) => file.kind === "tracked" && file.worktree) },
    { title: "Untracked", files: files.filter((file) => file.kind === "untracked") },
  ];
  return groups.filter((group) => group.files.length);
}

function badge(file: GitChanges["files"][number], group: string): { letter: string; label: string } {
  if (group === "Untracked") return { letter: "?", label: "Untracked" };
  if (group === "Conflicts") return { letter: "!", label: "Conflict" };
  const code = (group === "Staged" ? file.index : file.worktree) ?? "";
  return { letter: code, label: statusNames[code] ?? code };
}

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

function BranchStrip({ changes, onReload, reloading }: {
  changes?: GitChanges; onReload: () => void; reloading: boolean;
}) {
  const status = changes?.status;
  return <div className="git-strip" role="group" aria-label="Branch status">
    {status && <span className="git-pill git-pill-branch">{status.branch ?? (status.head ? "Detached HEAD" : "No commits yet")}</span>}
    {status?.upstream && <span className="git-strip-text">tracking <code>{status.upstream}</code></span>}
    {status?.divergence_known && <>
      <span className="git-pill" data-tone={status.ahead ? "ok" : undefined}>↑ {status.ahead} ahead</span>
      <span className="git-pill" data-tone={status.behind ? "warn" : undefined}>↓ {status.behind} behind</span>
    </>}
    {status && !status.divergence_known && status.upstream && <span className="git-pill">Divergence unavailable</span>}
    <button type="button" className="button secondary git-reload" onClick={onReload} disabled={reloading}>Reload Git</button>
  </div>;
}

function WorkingTree({ changes, pending, error }: { changes?: GitChanges; pending: boolean; error: Error | null }) {
  const heading = useId();
  const [showAll, setShowAll] = useState(false);
  const groups = changes ? groupFiles(changes.files) : [];
  const total = groups.reduce((sum, group) => sum + group.files.length, 0);
  let budget = showAll ? Infinity : FILE_LIMIT;
  const visible = groups.flatMap((group) => {
    const files = group.files.slice(0, Math.max(0, budget));
    budget -= files.length;
    return files.length ? [{ ...group, shown: files, total: group.files.length }] : [];
  });
  const hidden = total - visible.reduce((sum, group) => sum + group.shown.length, 0);
  return <section className="panel git-tree" aria-labelledby={heading}>
    <div className="panel-heading">
      <div>
        <h2 id={heading}>Working tree</h2>
        {changes && <p>{changes.files.length === 1 ? "1 changed file" : `${changes.files.length} changed files`}</p>}
      </div>
      {changes && <span className="git-pill git-status-totals">
        {changes.status.staged} staged · {changes.status.unstaged} unstaged · {changes.status.untracked} untracked
        {changes.status.conflicted > 0 && ` · ${changes.status.conflicted} conflicted`}
      </span>}
    </div>
    {pending && <p className="section-note" role="status">Reading the working tree…</p>}
    {error && <ErrorNotice error={error} />}
    {changes && (changes.files.length ? <>
      {visible.map((group) => <div className="git-file-group" key={group.title}>
        <h3>{group.title} <span>{group.total}</span></h3>
        <ul className="git-change-list">
          {group.shown.map((file, index) => {
            const { letter, label } = badge(file, group.title);
            return <li key={`${file.path}:${index}`}>
              <span className="git-file-badge" data-status={letter} role="img" aria-label={label}>{letter}</span>
              <span className="git-file-path">{file.original_path && <><span>{file.original_path}</span>{" → "}</>}{file.path}</span>
            </li>;
          })}
        </ul>
      </div>)}
      {hidden > 0 && <div className="git-graph-footer">
        <button type="button" className="button secondary" onClick={() => setShowAll(true)}>Show {hidden} more</button>
      </div>}
      {changes.truncated && <p className="section-note">Showing the first 200 changed paths. Counts include the full working tree.</p>}
    </> : <p className="section-note">Working tree is clean.</p>)}
  </section>;
}

function RefPills({ labels }: { labels: { key: string; text: string; kind: "head" | "local" | "remote" }[] }) {
  const shown = labels.slice(0, REF_LIMIT);
  const rest = labels.slice(REF_LIMIT);
  return <span className="git-refs">
    {shown.map((label) => <span className="git-label" data-kind={label.kind} key={label.key} title={label.text}>{label.text}</span>)}
    {rest.length > 0 && <span className="git-label" data-kind="more" title={rest.map((label) => label.text).join(", ")}>+{rest.length}</span>}
  </span>;
}

export function GitHistory(props: GitHistoryProps) {
  const { project } = props;
  return <GitInspection key={JSON.stringify([project.id, project.root_path, project.trusted])} {...props} />;
}

function GitInspection({ project, getHistory, getChanges, getActivity, children }: GitHistoryProps) {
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
  // Reads of one project run one at a time, so the count goes last to keep history from waiting.
  const activity = useCommitActivity(project, getActivity);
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
    void client.resetQueries({ queryKey: commitActivityKey(project), exact: true });
  }

  if (!project.trusted) {
    return <section className="panel" aria-labelledby={heading}>
      <div className="panel-heading"><h2 id={heading}>Git</h2></div>
      <p className="section-note">Trust this folder in Overview to inspect Git history and pull requests.</p>
    </section>;
  }

  return <div className="git-inspection">
    <BranchStrip changes={changes.data} onReload={reload} reloading={history.isFetching} />
    <CommitActivity activity={activity} />
    {children?.(ids, selectCommit)}
    <WorkingTree changes={changes.data} pending={changes.isPending} error={changes.error} />
    <section className="panel git-history" aria-labelledby={heading}>
      <div className="panel-heading">
        <div><h2 id={heading}>History</h2><p>Local and last-fetched remote-tracking branches.</p></div>
      </div>
      {history.isPending && <p className="section-note" role="status">Reading commit history…</p>}
      {history.error && <ErrorNotice error={history.error} />}
      {history.isSuccess && !commits.length && <p className="section-note">No commits yet.</p>}
      {commits.length > 0 && <ol aria-label="Commits" className="git-commit-list">
        {commits.map((commit, index) => {
          const label = dayLabel(commit.date);
          const newDay = index === 0 || dayKey(new Date(commit.date)) !== dayKey(new Date(commits[index - 1].date));
          const labels = [
            ...(first?.head === commit.id ? [{ key: "head", text: "HEAD", kind: "head" as const }] : []),
            ...(branches.get(commit.id) ?? []).map((branch) => ({
              key: `${branch.remote}:${branch.name}`, text: branch.name, kind: branch.remote ? "remote" as const : "local" as const,
            })),
          ];
          return <li key={commit.id}>
            {newDay && <p className="git-day" data-testid="git-day">{label}</p>}
            <button type="button" className="git-commit" aria-pressed={selected === commit.id}
              ref={(button) => { if (button) buttons.current.set(commit.id, button); else buttons.current.delete(commit.id); }}
              onClick={() => setSelected(commit.id)}>
              <GraphRow width={laneWidth} row={rows[index]} />
              <span className="git-subject">{commit.subject || "(No subject)"}</span>
              <RefPills labels={labels} />
              <time className="git-time" dateTime={commit.date} title={dates.format(new Date(commit.date))}>
                {timeFormat.format(new Date(commit.date))}
              </time>
              <code className="git-sha">{short(commit.id)}</code>
            </button>
            {current?.id === commit.id && <section className="git-commit-detail" aria-labelledby={detail}>
              <h3 id={detail}>Commit details</h3>
              <dl>
                <div><dt>Message</dt><dd>{current.subject || "(No subject)"}</dd></div>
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
          </li>;
        })}
      </ol>}
      {history.hasNextPage && <div className="git-graph-footer">
        <button type="button" className="button secondary"
          onClick={() => void history.fetchNextPage()}
          disabled={history.isFetching}>
          {history.isFetchingNextPage ? "Loading commits…" : "Load older commits"}
        </button>
      </div>}
    </section>
  </div>;
}
