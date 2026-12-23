import { useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { desktop } from "../desktop";
import type { Project, TerraformRun } from "../desktop";
import { ErrorNotice, Icon } from "../ui";

const outcomes = {
  no_changes: { label: "No changes", detail: "Terraform did not propose any changes.", warning: false },
  changes: { label: "Changes proposed", detail: "Inspect the full plan in your terminal before applying changes.", warning: false },
  failed: { label: "Preview failed", detail: "Check that this folder is initialized and that Terraform has the required variables, credentials, and backend access.", warning: true },
  timed_out: { label: "Preview timed out", detail: "Check backend connectivity and whether another operation holds the state lock before retrying.", warning: true },
  cli_unavailable: { label: "Terraform CLI unavailable", detail: "Install Terraform, make it available on PATH, and reopen Devpulse.", warning: true },
  invalid_output: { label: "Preview summary unavailable", detail: "Devpulse could not read a supported summary. Run a plan in your terminal to inspect the result.", warning: true },
  unsupported_backend: { label: "Unsupported backend", detail: "Devpulse does not queue HCP Terraform remote runs. Run this preview from your terminal.", warning: true },
} satisfies Record<TerraformRun["outcome"], { label: string; detail: string; warning: boolean }>;

const countLabels = { add: "To add", change: "To change", remove: "To remove", import: "To import" } as const;
const countKeys = ["add", "change", "remove", "import"] as const;
const previewKey = ["terraform-preview"] as const;
const historyKey = (projectId: string) => ["terraform-history", projectId] as const;
const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "medium" });

type Tone = "ok" | "idle" | "bad";
const tones: Record<TerraformRun["outcome"], Tone> = {
  no_changes: "idle",
  changes: "ok",
  failed: "bad",
  timed_out: "bad",
  cli_unavailable: "bad",
  invalid_output: "bad",
  unsupported_backend: "bad",
};
const failureChecklist = [
  "Folder is initialized",
  "Required variables are set",
  "Credentials and backend are reachable",
];

function duration(run: TerraformRun): string | null {
  const ms = Date.parse(run.finished_at) - Date.parse(run.started_at);
  if (!Number.isFinite(ms) || ms < 0) return null;
  const seconds = Math.round(ms / 1000);
  return seconds < 60 ? `${seconds} s` : `${Math.floor(seconds / 60)} min ${seconds % 60} s`;
}

/** Consecutive failed or timed-out previews, counted from the newest run. */
function failureStreak(runs: TerraformRun[]): number {
  let streak = 0;
  for (const run of runs) {
    if (run.outcome !== "failed" && run.outcome !== "timed_out") break;
    streak += 1;
  }
  return streak;
}

function StatusPill({ run }: { run: TerraformRun }) {
  return (
    <span className="status-pill" data-tone={tones[run.outcome]}>
      <span className="status-dot" aria-hidden="true" />
      {outcomes[run.outcome].label}
    </span>
  );
}

function RunTime({ value }: { value: string }) {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? <span>Time unavailable</span> : <time dateTime={value}>{dateFormat.format(date)}</time>;
}

function ChangeCounts({ counts, compact = false }: { counts: NonNullable<TerraformRun["counts"]>; compact?: boolean }) {
  return (
    <dl className={compact ? "terraform-counts-compact" : "terraform-counts"}>
      {countKeys.map((key) => (
        <div key={key} data-key={key}>
          <dt>{countLabels[key]}</dt>
          <dd data-zero={counts[key] === 0 || undefined}>{counts[key].toLocaleString()}</dd>
        </div>
      ))}
    </dl>
  );
}

export function TerraformHistory({ project, children }: { project: Project; children?: ReactNode }) {
  const client = useQueryClient();
  const queryKey = historyKey(project.id);
  const history = useQuery({
    queryKey,
    queryFn: () => desktop.listTerraformRuns(project.id),
    refetchOnMount: "always",
  });
  const previewing = useIsMutating({ mutationKey: previewKey }) > 0;
  const preview = useMutation({
    mutationKey: [...previewKey, project.id],
    mutationFn: () => desktop.previewTerraform(project.id),
    onSettled: async (run) => {
      if (run === null) return;
      const filter = { queryKey, exact: true };
      await client.cancelQueries(filter);
      await client.invalidateQueries(filter);
    },
  });
  const [latest, ...earlier] = history.data ?? [];
  const outcome = latest ? outcomes[latest.outcome] : undefined;
  const streak = failureStreak(history.data ?? []);
  const took = latest ? duration(latest) : null;

  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <p className="eyebrow">{project.name}</p>
          <h1>Terraform</h1>
          <p>Browse declared dependencies and preview proposed changes. Devpulse never applies them.</p>
        </div>
        <button className="button primary" type="button" disabled={!project.trusted || previewing}
          onClick={() => preview.mutate()}>
          <Icon name="toolchain" size={17} />
          {previewing ? "Preview in progress…" : "Preview changes"}
        </button>
      </header>

      <div className="terraform-info">
        <span className="terraform-info-mark" aria-hidden="true">i</span>
        <details>
          <summary>How previews work</summary>
          <p>
            Preview uses the current workspace in this initialized folder. Terraform may contact the configured
            backend and cloud services and run installed provider code. HCP Terraform remote runs are not supported.
          </p>
        </details>
      </div>
      {!project.trusted ? (
        <p className="notice"><strong>Folder not trusted.</strong> Grant trust in Overview to run a preview. Saved history remains available.</p>
      ) : null}
      <ErrorNotice error={preview.error} />
      {preview.isPending ? <p className="save-status" role="status">Waiting for confirmation or preview results…</p> : null}
      {preview.isSuccess ? (
        <p className="save-status" role="status">
          {preview.data === null ? "Preview canceled. No Terraform command ran." : `Preview recorded: ${outcomes[preview.data.outcome].label}.`}
        </p>
      ) : null}

      <div className="split-layout">
      <div className="split-main">{children}</div>
      <div className="split-rail">
      <section className="panel" aria-labelledby="terraform-latest">
        <div className="panel-heading">
          <h2 id="terraform-latest">Latest preview</h2>
          {latest ? <StatusPill run={latest} /> : null}
        </div>
        {history.isPending ? <p className="section-note" role="status">Loading saved previews…</p> : null}
        {history.isError ? (
          <div className="request-error">
            <ErrorNotice error={history.error} />
            <button className="button secondary" type="button" onClick={() => void history.refetch()}>Retry history</button>
          </div>
        ) : null}
        {latest && outcome ? (
          <>
            <div className="terraform-result">
              <p>{outcome.detail}</p>
              {latest.outcome === "failed" ? (
                <ul className="terraform-checklist" aria-label="Things to check">
                  {failureChecklist.map((item) => <li key={item}>{item}</li>)}
                </ul>
              ) : null}
              <div className="terraform-run-meta">
                <RunTime value={latest.finished_at} />
                {took ? <span>Took {took}</span> : null}
              </div>
            </div>
            {latest.counts ? <ChangeCounts counts={latest.counts} /> : null}
          </>
        ) : history.isSuccess ? (
          <p className="section-note">No saved previews yet.</p>
        ) : null}
      </section>

      {earlier.length > 0 ? (
        <section className="panel" aria-labelledby="terraform-history">
          <div className="panel-heading">
            <h2 id="terraform-history">Preview history</h2>
            <span className="snapshot-state">{earlier.length} {earlier.length === 1 ? "earlier preview" : "earlier previews"}</span>
          </div>
          {streak >= 2 ? <p className="terraform-streak" role="status">{streak} failed in a row</p> : null}
          <ol className="terraform-history">
            {earlier.map((run) => (
              <li key={run.id} data-tone={tones[run.outcome]}>
                <span className="status-dot" aria-hidden="true" />
                <strong>{outcomes[run.outcome].label}</strong>
                {run.counts ? <ChangeCounts compact counts={run.counts} /> : null}
                <RunTime value={run.finished_at} />
              </li>
            ))}
          </ol>
        </section>
      ) : null}
      </div>
      </div>
    </>
  );
}
