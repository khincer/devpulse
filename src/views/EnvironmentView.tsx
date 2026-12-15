import { useId, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { Project } from "../desktop";
import { ErrorNotice, Icon, SummaryTiles } from "../ui";
import "./EnvironmentView.css";

type Entry = { name: string; has_value: boolean };
type StateFilter = "all" | "set" | "empty";

const OPEN_BY_DEFAULT = 2;
const OTHER = "Other";

const plural = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`;

/**
 * Groups keys by the text before their first underscore. A prefix with a
 * single key would only add a section header, so those are gathered into one
 * trailing "Other" group.
 */
function groupKeys(entries: Entry[]): { title: string; entries: Entry[] }[] {
  const byPrefix = new Map<string, Entry[]>();
  for (const entry of entries) {
    const prefix = entry.name.split("_")[0];
    byPrefix.set(prefix, [...(byPrefix.get(prefix) ?? []), entry]);
  }
  const groups: { title: string; entries: Entry[] }[] = [];
  const singles: Entry[] = [];
  for (const [prefix, members] of byPrefix) {
    if (members.length > 1) groups.push({ title: `${prefix}_`, entries: members });
    else singles.push(...members);
  }
  groups.sort((left, right) => (left.title < right.title ? -1 : left.title > right.title ? 1 : 0));
  if (singles.length) groups.push({ title: OTHER, entries: singles });
  return groups;
}

function KeyState({ entry }: { entry: Entry }) {
  return (
    <li className="env-key" data-state={entry.has_value ? "set" : "empty"}>
      {entry.has_value ? <Icon name="lock" size={15} /> : <span className="env-ring" aria-hidden="true" />}
      <code title={entry.name}>{entry.name}</code>
      <span>{entry.has_value ? "Set" : "Empty"}</span>
    </li>
  );
}

export function EnvironmentView({ project }: { project: Project }) {
  const inspection = useQuery({
    queryKey: ["environment", project.id, project.root_path],
    queryFn: () => desktop.inspectEnvironment(project.id),
    staleTime: 30_000,
  });
  const keysHeading = useId();
  const filesHeading = useId();
  const attentionHeading = useId();
  const [fileName, setFileName] = useState<string>();
  const [query, setQuery] = useState("");
  const [state, setState] = useState<StateFilter>("all");
  const [toggled, setToggled] = useState<Record<string, boolean>>({});

  const files = inspection.data?.files ?? [];
  const file = files.find((candidate) => candidate.name === fileName) ?? files[0];
  const everyEntry = files.flatMap((candidate) => candidate.entries);
  const emptyEntries = files.flatMap((candidate) => candidate.entries
    .filter((entry) => !entry.has_value).map((entry) => ({ file: candidate.name, name: entry.name })));
  const needle = query.trim().toLowerCase();
  const narrowed = needle !== "" || state !== "all";
  const visible = (file?.entries ?? []).filter((entry) => entry.name.toLowerCase().includes(needle)
    && (state === "all" || (state === "set") === entry.has_value));
  const groups = groupKeys(visible);
  const setCount = file?.entries.filter((entry) => entry.has_value).length ?? 0;
  const fileCount = file?.entries.length ?? 0;
  const stateButtons: [StateFilter, string, number][] = [
    ["all", "All", fileCount], ["set", "Set", setCount], ["empty", "Empty", fileCount - setCount],
  ];

  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <p className="eyebrow">Project workspace</p>
          <h1>Environment</h1>
          <p className="path">{project.name} / Configuration keys</p>
        </div>
        <div className="heading-actions">
          <span className="env-privacy-pill" title="Values are never displayed. Only keys and whether they are set are shown.">
            <Icon name="lock" size={14} /> Values never shown
          </span>
          <button type="button" className="button secondary" disabled={inspection.isFetching} onClick={() => void inspection.refetch()}>
            <Icon name="refresh" size={16} /> Rescan keys
          </button>
        </div>
      </header>
      <ErrorNotice error={inspection.error} />
      {inspection.isPending ? <p className="section-note" role="status">Scanning environment keys…</p> : null}
      {inspection.data && !file ? (
        <section className="panel" aria-labelledby={keysHeading}>
          <h2 id={keysHeading} className="visually-hidden">Project .env files</h2>
          <p className="section-note">No readable .env files found in the project root.</p>
        </section>
      ) : null}
      {file ? (
        <div className="split-layout">
          <section className="panel env-panel" aria-labelledby={keysHeading}>
            <h2 id={keysHeading} className="visually-hidden">Project .env files</h2>
            <div className="env-toolbar">
              <label className="env-search">
                <Icon name="search" size={16} />
                <input type="search" placeholder="Search keys" aria-label="Search keys" value={query}
                  onChange={(event) => setQuery(event.target.value)} />
              </label>
              <div className="env-segment" role="group" aria-label="Filter by state">
                {stateButtons.map(([id, label, count]) => (
                  <button key={id} type="button" className="button secondary" aria-pressed={state === id}
                    onClick={() => setState(id)}>{label} {count}</button>
                ))}
              </div>
            </div>
            {!file.entries.length ? <p className="section-note">No recognized keys.</p> : null}
            {file.entries.length > 0 && !groups.length ? <p className="section-note">No keys match.</p> : null}
            {groups.map((group, index) => {
              const id = `${file.name}:${group.title}`;
              const open = toggled[id] ?? (narrowed || index < OPEN_BY_DEFAULT);
              const empty = group.entries.filter((entry) => !entry.has_value).length;
              return (
                <details key={id} className="env-group" open={open}
                  onToggle={(event) => {
                    const now = event.currentTarget.open;
                    // Only a user's click differs from what was rendered; our own expand-on-search does not.
                    if (now !== open) setToggled((previous) => ({ ...previous, [id]: now }));
                  }}>
                  <summary>
                    <b>{group.title}</b>
                    <span className="env-group-counts">
                      <span className="env-pill">{plural(group.entries.length, "key", "keys")}</span>
                      {empty > 0 ? <span className="env-pill" data-tone="warn">{empty} empty</span> : null}
                    </span>
                  </summary>
                  <ul className="env-keys">
                    {group.entries.map((entry) => <KeyState key={entry.name} entry={entry} />)}
                  </ul>
                </details>
              );
            })}
          </section>

          <div className="split-rail">
            <SummaryTiles label="Environment summary" tiles={[
              { label: "Files", value: files.length },
              { label: "Keys", value: everyEntry.length },
              { label: "Set", value: everyEntry.filter((entry) => entry.has_value).length },
              { label: "Empty", value: emptyEntries.length, tone: "warn" },
            ]} />
            <section className="panel" aria-labelledby={filesHeading}>
              <div className="panel-heading"><h2 id={filesHeading}>Files</h2></div>
              <ul className="env-files">
                {files.map((candidate) => (
                  <li key={candidate.name}>
                    <button type="button" aria-pressed={candidate.name === file.name}
                      onClick={() => { setFileName(candidate.name); setQuery(""); setState("all"); }}>
                      <Icon name="environment" size={16} />
                      <code>{candidate.name}</code>{" "}
                      <span>{plural(candidate.entries.length, "key", "keys")}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </section>
            <section className="panel" aria-labelledby={attentionHeading}>
              <div className="panel-heading">
                <h2 id={attentionHeading}>Needs attention</h2>
                {emptyEntries.length ? <span className="env-pill" data-tone="warn">{emptyEntries.length} empty</span> : null}
              </div>
              {emptyEntries.length ? (
                <ul className="env-attention">
                  {emptyEntries.map((entry) => (
                    <li key={`${entry.file}:${entry.name}`}>
                      <span className="env-ring" aria-hidden="true" />
                      <code title={entry.name}>{entry.name}</code>
                      {files.length > 1 ? <span>{entry.file}</span> : null}
                    </li>
                  ))}
                </ul>
              ) : <p className="section-note">Every key has a value.</p>}
            </section>
            <p className="env-privacy">
              <Icon name="lock" size={16} />
              <span>Values are never displayed. Only keys and whether they are set are shown.</span>
            </p>
          </div>
        </div>
      ) : null}
    </>
  );
}
