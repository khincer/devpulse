import { useEffect, useId, useRef, useState } from "react";
import { useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { MonitorRecord, Project } from "../desktop";
import { ErrorNotice, Icon, SummaryTiles } from "../ui";

const PAGE_SIZE = 20;
const kinds = { http: "HTTP", process: "Process" } satisfies Record<MonitorRecord["kind"], string>;
const statuses = {
  http: { healthy: "Healthy", unhealthy: "Unhealthy", unavailable: "Unavailable" },
  process: { healthy: "Running", unhealthy: "Not running", unavailable: "Unavailable" },
} satisfies Record<MonitorRecord["kind"], Record<MonitorRecord["status"], string>>;
const checkedTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "medium" });
const tones = { healthy: "ok", unhealthy: "bad", unavailable: "warn" } satisfies Record<MonitorRecord["status"], string>;
const exampleManifest = JSON.stringify({
  checks: [
    { name: "API", kind: "http", url: "http://127.0.0.1:3000/health" },
    { name: "Worker", kind: "process", executable: "worker.exe" },
  ],
}, null, 2);
const setupRules = [
  "Up to 8 checks per project.",
  "HTTP checks accept local addresses only.",
  "Process checks take an executable name, not a path.",
];
const monitorHistoryKey = (projectId: string) => ["monitor-history", projectId] as const;

function monitorKey(record: MonitorRecord) {
  return `${record.kind}:${record.name}`;
}

function latestByMonitor(records: MonitorRecord[]) {
  const latest = new Map<string, MonitorRecord>();
  for (const record of records) {
    const key = monitorKey(record);
    if (!latest.has(key)) latest.set(key, record);
  }
  return [...latest.values()];
}

function MonitorRow({ record }: { record: MonitorRecord }) {
  const date = new Date(record.checked_at);
  return (
    <li className="monitor-row" data-tone={tones[record.status]}>
      <div className="monitor-name">
        <strong><span className="status-dot" aria-hidden="true" />{record.name}</strong>
        <span>{kinds[record.kind]}</span>
      </div>
      <div className="monitor-outcome">
        <strong data-status={record.status}>{statuses[record.kind][record.status]}</strong>
        {record.http_status !== null ? <span>HTTP {record.http_status}</span> : null}
        {record.latency_ms !== null ? <span>{record.latency_ms} ms</span> : null}
      </div>
      {Number.isNaN(date.getTime()) ? <span>Time unavailable</span> :
        <time dateTime={record.checked_at}>{checkedTime.format(date)}</time>}
    </li>
  );
}

function SetupCard() {
  const [copy, setCopy] = useState<"idle" | "copied" | "failed">("idle");
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const copyExample = async () => {
    try {
      await navigator.clipboard.writeText(exampleManifest);
      setCopy("copied");
    } catch {
      setCopy("failed");
    }
    clearTimeout(timer.current);
    timer.current = setTimeout(() => setCopy("idle"), 2000);
  };
  return (
    <section className="panel monitor-setup" aria-labelledby="monitor-setup">
      <div className="panel-heading">
        <h2 id="monitor-setup">Configure checks</h2>
        <button className="button secondary" type="button" onClick={() => void copyExample()}>
          {copy === "copied" ? "Copied" : copy === "failed" ? "Copy failed" : "Copy example"}
        </button>
      </div>
      <p className="monitor-config">Add other checks in <code>.devpulse/monitors.json</code> in the project folder.</p>
      <pre className="monitor-example" tabIndex={0} aria-label="Example monitors.json"><code>{exampleManifest}</code></pre>
      <ul className="monitor-rules">
        {setupRules.map((rule) => <li key={rule}>{rule}</li>)}
      </ul>
    </section>
  );
}

function LocalHealthCheck({ project }: { project: Project }) {
  const id = useId();
  const client = useQueryClient();
  const queryKey = ["local-health", project.id, project.root_path] as const;
  const config = useQuery({
    queryKey,
    queryFn: () => desktop.getLocalHealth(project.id),
    refetchOnMount: "always",
    retry: false,
  });
  const [draft, setDraft] = useState<{ url: string; expectedUrl: string | null }>();
  const save = useMutation({
    mutationFn: ({ url, expectedUrl }: { url: string; expectedUrl: string | null }) =>
      desktop.setLocalHealth(project.id, url, expectedUrl),
    onMutate: () => client.cancelQueries({ queryKey, exact: true }),
    onSuccess: (_, { url }) => {
      client.setQueryData(queryKey, url);
      setDraft(undefined);
    },
  });
  const reload = () => {
    setDraft(undefined);
    save.reset();
    void config.refetch();
  };
  const url = draft?.url ?? config.data ?? "";
  return (
    <section className="panel" aria-labelledby={`${id}-heading`}>
      <div className="panel-heading">
        <h2 id={`${id}-heading`}>Local health check</h2>
      </div>
      <form className="monitor-health-form" onSubmit={(event) => {
        event.preventDefault();
        if (draft?.url.trim()) save.mutate({ ...draft, url: draft.url.trim() });
      }}>
        <p id={`${id}-hint`}>Enter a plain HTTP loopback URL for your running app. Saving writes this check to <code>.devpulse/monitors.json</code>.</p>
        {config.isFetching && !config.isSuccess ? <p role="status">Loading health check…</p> : null}
        <ErrorNotice error={config.error ?? save.error} />
        {config.isError || save.isError ? (
          <button className="button secondary" type="button" onClick={reload}>Reload configuration</button>
        ) : null}
        {config.isSuccess ? (
          <>
            <label htmlFor={id}>Local health URL</label>
            <input id={id} type="url" required maxLength={2048} autoComplete="off"
              aria-describedby={`${id}-hint`} placeholder="http://127.0.0.1:3000/health"
              value={url} disabled={save.isPending}
              onChange={(event) => {
                if (save.isSuccess) save.reset();
                setDraft({ url: event.target.value, expectedUrl: draft ? draft.expectedUrl : config.data });
              }} />
            <button className="button secondary" type="submit"
              disabled={save.isPending || !draft?.url.trim() || draft.url.trim() === draft.expectedUrl}>
              {save.isPending ? "Saving…" : "Save health check"}
            </button>
            {save.isSuccess ? <p role="status">Local health check saved.</p> : null}
          </>
        ) : null}
      </form>
    </section>
  );
}

export function MonitorHistory({ project }: { project: Project }) {
  const client = useQueryClient();
  const projectId = project.id;
  const [visibleCount, setVisibleCount] = useState(PAGE_SIZE);
  const queryKey = monitorHistoryKey(projectId);
  const mutationKey = ["check-monitors", projectId] as const;
  const history = useQuery({
    queryKey,
    queryFn: () => desktop.listMonitorHistory(projectId),
    refetchOnMount: "always",
  });
  const checking = useIsMutating({ mutationKey, exact: true }) > 0;
  const check = useMutation({
    mutationKey,
    mutationFn: () => desktop.checkMonitors(projectId),
    onSettled: async () => {
      const filter = { queryKey, exact: true };
      await client.cancelQueries(filter);
      await client.invalidateQueries(filter);
    },
  });

  useEffect(() => {
    let dispose: (() => void) | undefined;
    let stopped = false;
    const filter = { queryKey: monitorHistoryKey(projectId), exact: true };
    void desktop.onMonitorsChecked((changedProjectId) => {
      if (stopped || changedProjectId !== projectId) return;
      void client.cancelQueries(filter).then(() => {
        if (!stopped) return client.invalidateQueries(filter);
      });
    }).then((unlisten) => {
      if (stopped) unlisten();
      else dispose = unlisten;
    }, () => undefined);
    return () => {
      stopped = true;
      dispose?.();
    };
  }, [client, projectId]);

  const records = history.data ?? [];
  const latest = latestByMonitor(records);
  const noChecks = check.isSuccess && check.data === 0;

  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <p className="eyebrow">{project.name}</p>
          <h1>Monitoring</h1>
          <p>Check local HTTP responses and see whether Windows processes are running.</p>
        </div>
        <button className="button primary" type="button" disabled={!project.trusted || checking}
          onClick={() => check.mutate()}>
          <Icon name="pulse" size={17} />
          {checking ? "Checking…" : "Check now"}
        </button>
      </header>
      {!project.trusted ? (
        <p className="notice"><strong>Folder not trusted.</strong> Grant trust in Overview to run checks. Saved results remain available.</p>
      ) : null}
      <ErrorNotice error={check.error} />
      {check.isSuccess ? (
        <p className="save-status" role="status">
          {noChecks ? "No checks configured." : `${check.data} ${check.data === 1 ? "check" : "checks"} recorded.`}
        </p>
      ) : null}
      <div className="split-layout">
        <div className="split-main">
          <section className="panel" aria-labelledby="monitor-latest">
            <div className="panel-heading">
              <div>
                <h2 id="monitor-latest">Latest results</h2>
                <p>Most recent saved result for each check.</p>
              </div>
            </div>
            {history.isPending ? <p className="section-note" role="status">Loading saved checks…</p> : null}
            {history.isError ? (
              <div className="request-error">
                <ErrorNotice error={history.error} />
                <button className="button secondary" type="button" onClick={() => void history.refetch()}>Retry history</button>
              </div>
            ) : null}
            {latest.length > 0 ? (
              <ul className="monitor-list monitor-cards">
                {latest.map((record) => <MonitorRow key={monitorKey(record)} record={record} />)}
              </ul>
            ) : history.isSuccess ? (
              <div className="monitor-cards" aria-hidden="true">
                {[0, 1, 2].map((slot) => <div key={slot} className="monitor-ghost" />)}
              </div>
            ) : null}
            {history.isSuccess && !latest.length ? <p className="section-note">No saved checks yet.</p> : null}
          </section>
          {records.length > 0 ? (
            <section className="panel" aria-labelledby="monitor-history">
              <div className="panel-heading">
                <h2 id="monitor-history">Check history</h2>
                <span className="snapshot-state">{Math.min(visibleCount, records.length)} of {records.length} results</span>
              </div>
              <ol className="monitor-list">
                {records.slice(0, visibleCount).map((record, index) => (
                  <MonitorRow key={`${monitorKey(record)}:${record.checked_at}:${index}`} record={record} />
                ))}
              </ol>
              {records.length > visibleCount ? (
                <div className="monitor-pagination">
                  <button className="button secondary" type="button" onClick={() => setVisibleCount((count) => count + PAGE_SIZE)}>
                    Show older checks
                  </button>
                </div>
              ) : null}
            </section>
          ) : null}
        </div>
        <div className="split-rail">
          <SummaryTiles label="Monitor summary" tiles={[
            { label: "Checks", value: latest.length },
            { label: "Passing", value: latest.filter((record) => record.status === "healthy").length, tone: "ok" },
            { label: "Failing", value: latest.filter((record) => record.status === "unhealthy").length, tone: "bad" },
            { label: "No result", value: latest.filter((record) => record.status === "unavailable").length, tone: "warn" },
          ]} />
          {project.trusted ? <LocalHealthCheck key={JSON.stringify([project.id, project.root_path])} project={project} /> : null}
          <SetupCard />
        </div>
      </div>
    </>
  );
}
