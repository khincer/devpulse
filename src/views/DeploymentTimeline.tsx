import { useEffect, useId, useRef, useState } from "react";
import { useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { DeploymentRecord, DeployProvider, Project, ProviderError, ProviderOutcome } from "../desktop";
import { ErrorNotice, Icon, SummaryTiles, type SummaryTile } from "../ui";
import { ActionsRunDetail } from "./ActionsRunDetail";
import type { ActionsRunSelection } from "./actionsDiagram";
import { isProviderDeployment, localDayKey, localMidnight, pageDeployments, shiftLocalDay } from "./deploymentHistory";
import { ProviderIcon } from "./ProviderIcons";

const providers: Record<DeployProvider, string> = {
  gh: "GitHub",
  vercel: "Vercel",
  railway: "Railway",
  aws: "AWS",
};
const providerChoices = Object.entries(providers);
const providerErrors: Record<ProviderError, string> = {
  not_configured: "This provider is not linked or configured for the project.",
  cli_not_found: "Install the provider CLI and make it available on PATH.",
  auth_required: "Sign in to the provider CLI and try again.",
  request_failed: "The provider request failed. Cached history was kept.",
  invalid_response: "The CLI returned an unexpected response. Cached history was kept.",
  timed_out: "The provider did not respond in time. Cached history was kept.",
};
const providerProblems: Record<ProviderError, string> = {
  not_configured: "not linked",
  cli_not_found: "CLI not found",
  auth_required: "sign-in needed",
  request_failed: "refresh failed",
  invalid_response: "refresh failed",
  timed_out: "refresh failed",
};
const deploymentTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
const deploymentDay = new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric" });
const rowTime = new Intl.DateTimeFormat(undefined, { timeStyle: "short" });
const weekMs = 7 * 24 * 60 * 60 * 1000;

function statusKey(state: string) {
  return state.toLowerCase().replace(/[_-]+/g, " ").trim() || "unknown";
}

function formatState(state: string) {
  const words = statusKey(state);
  return words.charAt(0).toUpperCase() + words.slice(1);
}

const okStates = /^(success|succeeded|successful|ready|active|completed?|deployed)$/;
const badStates = /fail|error|cancel|timed out|rollback/;
const liveStates = /progress|pending|queued|building|deploying|running|waiting|initializ/;

function weekTiles(records: DeploymentRecord[]): SummaryTile[] {
  const since = Date.now() - weekMs;
  const recent = records.filter((record) => new Date(record.occurred_at).getTime() >= since);
  const count = (test: (state: string) => boolean) => recent.filter((record) => test(statusKey(record.state))).length;
  return [
    { label: "Deploys, 7 days", value: recent.length },
    { label: "Successful", value: count((state) => okStates.test(state)), tone: "ok" },
    { label: "Needs attention", value: count((state) => badStates.test(state)), tone: "bad" },
    { label: "In flight", value: count((state) => liveStates.test(state)), tone: "info" },
  ];
}

type Tone = "ok" | "bad" | "live" | "idle";

function toneOf(state: string): Tone {
  const key = statusKey(state);
  if (okStates.test(key)) return "ok";
  if (badStates.test(key)) return "bad";
  if (liveStates.test(key)) return "live";
  return "idle";
}

function latestByEnvironment(records: DeploymentRecord[]) {
  const since = Date.now() - weekMs;
  const groups = new Map<string, { latest: DeploymentRecord; week: number }>();
  for (const record of records) {
    if (!record.environment) continue;
    const group = groups.get(record.environment) ?? { latest: record, week: 0 };
    if (Date.parse(record.occurred_at) > Date.parse(group.latest.occurred_at)) group.latest = record;
    if (Date.parse(record.occurred_at) >= since) group.week += 1;
    groups.set(record.environment, group);
  }
  return [...groups.entries()]
    .map(([environment, group]) => ({ environment, ...group }))
    .sort((left, right) => Date.parse(right.latest.occurred_at) - Date.parse(left.latest.occurred_at)
      || (left.environment < right.environment ? -1 : 1));
}

function formatTime(occurredAt: string) {
  const date = new Date(occurredAt);
  return Number.isNaN(date.valueOf()) ? "Time unavailable" : deploymentTime.format(date);
}

function DeploymentDrawer({ record, onDismiss }: { record: DeploymentRecord; onDismiss: () => void }) {
  const node = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useEffect(() => {
    const dialog = node.current;
    if (!dialog) return;
    if (typeof dialog.showModal === "function") dialog.showModal();
    else dialog.open = true;
    return () => {
      if (dialog.open && typeof dialog.close === "function") dialog.close();
    };
  }, []);
  const dismiss = () => {
    const dialog = node.current;
    if (dialog?.open) {
      if (typeof dialog.close === "function") dialog.close();
      else dialog.open = false;
    }
    onDismiss();
  };

  return (
    <dialog ref={node} className="deployment-drawer" aria-labelledby={titleId}
      onCancel={(event) => { event.preventDefault(); dismiss(); }}>
      <div className="panel-heading">
        <div>
          <p className="eyebrow">{providers[record.provider]}</p>
          <h2 id={titleId}>{record.title}</h2>
        </div>
        <button className="button secondary" type="button" autoFocus onClick={dismiss}>Close details</button>
      </div>
      <dl className="deployment-details">
        <div><dt>Status</dt><dd>{formatState(record.state)}</dd></div>
        <div><dt>Occurred</dt><dd><time dateTime={record.occurred_at}>{formatTime(record.occurred_at)}</time></dd></div>
        <div><dt>Record ID</dt><dd><code>{record.external_id}</code></dd></div>
        {record.environment && <div><dt>Environment</dt><dd>{record.environment}</dd></div>}
        {record.revision && <div><dt>Revision</dt><dd><code>{record.revision}</code></dd></div>}
        {record.url && <div><dt>Provider URL</dt><dd><code>{record.url}</code></dd></div>}
      </dl>
    </dialog>
  );
}

/** Unlinked providers are shown on their icon; only real problems need a sentence. */
function RefreshOutcomes({ outcomes }: { outcomes: ProviderOutcome[] }) {
  const problems = outcomes.filter(({ error }) => error && error !== "not_configured");
  if (!problems.length) return null;
  return (
    <ul className="deployment-outcomes" aria-label="Provider refresh results" aria-live="polite">
      {problems.map(({ provider, error }) => (
        <li key={provider}>
          <strong>{providers[provider]}</strong>
          <span className="warning-text">{error ? providerErrors[error] : ""}</span>
        </li>
      ))}
    </ul>
  );
}

function ProviderLine({ records, outcomes }: { records: DeploymentRecord[]; outcomes: ProviderOutcome[] }) {
  return (
    <span className="provider-line" role="group" aria-label="Providers">
      {(Object.keys(providers) as DeployProvider[]).map((id) => {
        const count = records.filter((record) => record.provider === id).length;
        const problem = outcomes.find((outcome) => outcome.provider === id)?.error ?? null;
        const detail = problem ? providerProblems[problem]
          : count ? `${count} ${count === 1 ? "record" : "records"}` : "no records yet";
        const tone = problem ? (problem === "not_configured" ? "off" : "warn") : count ? "ok" : "off";
        const label = `${providers[id]} · ${detail}`;
        return (
          <span key={id} className="provider-icon" data-tone={tone} role="img" tabIndex={0}
            aria-label={label} data-tip={label}>
            <ProviderIcon provider={id} />
          </span>
        );
      })}
    </span>
  );
}

export function DeploymentTimeline({ project, runSelection, onDismissRun }: {
  project: Project;
  runSelection?: ActionsRunSelection;
  onDismissRun?: () => void;
}) {
  const client = useQueryClient();
  const heading = useRef<HTMLHeadingElement>(null);
  const [provider, setProvider] = useState<DeployProvider | "">("");
  const [state, setState] = useState("");
  const [today, setToday] = useState(() => localDayKey(new Date()));
  const [selectedDay, setSelectedDay] = useState<string>();
  const [selectedPage, setSelectedPage] = useState<{ day: string; index: number }>();
  const [details, setDetails] = useState<DeploymentRecord>();
  const detailsTrigger = useRef<HTMLButtonElement>(null);
  const queryKey = ["deployments", project.id] as const;
  const mutationKey = ["refresh-deployments", project.id] as const;
  const history = useQuery({ queryKey, queryFn: () => desktop.listDeployments(project.id) });
  const refreshing = useIsMutating({ mutationKey, exact: true }) > 0;
  const refresh = useMutation({
    mutationKey,
    mutationFn: (selectedProvider: DeployProvider | null) => desktop.refreshDeployments(project.id, selectedProvider),
    onSettled: async () => {
      const filter = { queryKey, exact: true };
      await client.cancelQueries(filter);
      await client.invalidateQueries(filter);
    },
  });

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout>;
    const updateToday = () => {
      clearTimeout(timer);
      const now = new Date();
      const day = localDayKey(now);
      setToday(day);
      const midnight = localMidnight(shiftLocalDay(day, 1));
      timer = setTimeout(updateToday, midnight.getTime() - now.getTime());
    };
    updateToday();
    window.addEventListener("focus", updateToday);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("focus", updateToday);
    };
  }, []);

  const day = selectedDay ?? today;
  const records = (history.data ?? []).filter(isProviderDeployment);
  const recordStates = [...new Set(records.map((record) => statusKey(record.state)))].sort();
  const { rows, page, pageCount } = pageDeployments(records, day,
    (record) => (!provider || record.provider === provider) && (!state || statusKey(record.state) === state),
    selectedPage?.day === day ? selectedPage.index : 0);
  const chooseDay = (nextDay?: string) => {
    setSelectedDay(nextDay);
    setSelectedPage(undefined);
  };
  const dismiss = () => {
    setDetails(undefined);
    detailsTrigger.current?.focus();
  };

  const environments = latestByEnvironment(records);
  const outcomes = refresh.data ?? [];
  const noneLinked = outcomes.length === providerChoices.length && outcomes.every(({ error }) => error === "not_configured");

  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <h1 tabIndex={-1} ref={heading}>Deployments</h1>
          <p>Deployments fetched from providers for this project.</p>
        </div>
        <div className="heading-actions">
          <ProviderLine records={records} outcomes={outcomes} />
          <button type="button" className="button primary" disabled={!project.trusted || refreshing}
            onClick={() => refresh.mutate(provider || null)}>
            <Icon name="refresh" size={17} />
            {refreshing ? "Refreshing…" : provider ? `Refresh ${providers[provider]}` : "Refresh history"}
          </button>
        </div>
      </header>
      {!project.trusted && (
        <p className="notice"><strong>Folder not trusted.</strong> You can read saved history. Grant trust in Overview to refresh it.</p>
      )}
      <ErrorNotice error={refresh.error} />
      <RefreshOutcomes outcomes={outcomes} />

      {runSelection?.projectId === project.id && onDismissRun && (
        <ActionsRunDetail selection={runSelection} trusted={project.trusted} onDismiss={() => {
          onDismissRun();
          heading.current?.focus();
        }} />
      )}

      <div className={records.length ? "split-layout" : undefined}>
        <div className="split-main">
          <section className="panel deployment-panel" aria-labelledby="deployment-history">
            <h2 id="deployment-history" className="visually-hidden">Deployment history</h2>
            <div className="deployment-toolbar" role="toolbar" aria-label="Deployment day and filters">
              <time dateTime={day} aria-live="polite">{deploymentDay.format(localMidnight(day))}</time>
              <div className="deployment-segment" role="group" aria-label="Deployment day">
                <button type="button" className="button secondary" onClick={() => chooseDay(shiftLocalDay(day, -1))}>Previous day</button>
                <button type="button" className="button secondary" onClick={() => {
                  setToday(localDayKey(new Date()));
                  chooseDay();
                }}>Today</button>
                <button type="button" className="button secondary" disabled={day >= today}
                  onClick={() => chooseDay(shiftLocalDay(day, 1))}>Next day</button>
              </div>
              <div className="deployment-filters">
                <select aria-label="Provider" value={provider}
                  onChange={(event) => { setProvider(event.target.value as DeployProvider | ""); setSelectedPage(undefined); }}>
                  <option value="">All providers</option>
                  {providerChoices.map(([id, name]) => <option key={id} value={id}>{name}</option>)}
                </select>
                <select aria-label="Status" value={state}
                  onChange={(event) => { setState(event.target.value); setSelectedPage(undefined); }}>
                  <option value="">All statuses</option>
                  {recordStates.map((item) => <option key={item} value={item}>{formatState(item)}</option>)}
                </select>
                {(provider || state) && (
                  <button type="button" className="button secondary" onClick={() => {
                    setProvider(""); setState(""); setSelectedPage(undefined);
                  }}>
                    Clear filters
                  </button>
                )}
              </div>
            </div>
            {history.isPending && <p className="section-note" role="status">Loading saved history…</p>}
            {history.isError && (
              <div className="request-error">
                <ErrorNotice error={history.error} />
                <button type="button" className="button secondary" onClick={() => void history.refetch()}>Retry history</button>
              </div>
            )}
            {rows.length > 0 && (
              <ol className="deployment-list">
                {rows.map((record) => (
                  <li key={`${record.provider}:${record.external_id}`}>
                    <button className="deployment-row" type="button" aria-haspopup="dialog" data-tone={toneOf(record.state)}
                      onClick={(event) => {
                        detailsTrigger.current = event.currentTarget;
                        setDetails(record);
                      }}>
                      <span className="status-dot" aria-hidden="true" />
                      <span className="deployment-name">
                        <strong>{record.title}</strong>
                        <span>{providers[record.provider]}</span>
                      </span>
                      <span className="deployment-env">
                        {record.environment && <span className="env-pill" data-env={record.environment}>{record.environment}</span>}
                      </span>
                      <span className="deployment-state">{formatState(record.state)}</span>
                      <time dateTime={record.occurred_at}>
                        {Number.isNaN(Date.parse(record.occurred_at)) ? "Time unavailable" : rowTime.format(new Date(record.occurred_at))}
                      </time>
                    </button>
                  </li>
                ))}
              </ol>
            )}
            {pageCount > 1 && (
              <div className="deployment-row-controls" role="group" aria-label="Deployment pages">
                <button type="button" className="button secondary" disabled={page === 0}
                  onClick={() => setSelectedPage({ day, index: page - 1 })}>Previous page</button>
                <span className="snapshot-state" role="status">Page {page + 1} of {pageCount}</span>
                <button type="button" className="button secondary" disabled={page === pageCount - 1}
                  onClick={() => setSelectedPage({ day, index: page + 1 })}>Next page</button>
              </div>
            )}
            {history.isSuccess && rows.length === 0 && (
              <p className="section-note">
                {provider || state ? "No deployments match these filters."
                  : noneLinked && !records.length ? "No deployment provider is linked to this project."
                    : project.trusted && !outcomes.length ? "No saved deployments for this day. Refresh history to check providers."
                      : "No saved deployments for this day."}
              </p>
            )}
          </section>
        </div>
        {records.length > 0 && <div className="split-rail">
          {environments.length > 0 && (
            <section className="panel" aria-labelledby="deployment-environments">
              <div className="panel-heading"><h2 id="deployment-environments">Latest by environment</h2></div>
              <ul className="environment-list">
                {environments.map(({ environment, latest, week }) => (
                  <li key={environment} data-tone={toneOf(latest.state)}>
                    <span className="env-pill" data-env={environment}>{environment}</span>
                    <span className="environment-state">
                      <span><span className="status-dot" aria-hidden="true" />{formatState(latest.state)}</span>
                      <small>{formatTime(latest.occurred_at)}</small>
                    </span>
                    <small>{week} in 7 days</small>
                  </li>
                ))}
              </ul>
            </section>
          )}
          <SummaryTiles label="Deployments, last 7 days" tiles={weekTiles(records)} />
        </div>}
      </div>
      {details && <DeploymentDrawer record={details} onDismiss={dismiss} />}
    </>
  );
}
