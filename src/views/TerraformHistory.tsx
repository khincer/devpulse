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

function RunTime({ value }: { value: string }) {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? <span>Time unavailable</span> : <time dateTime={value}>{dateFormat.format(date)}</time>;
}

function ChangeCounts({ counts, compact = false }: { counts: NonNullable<TerraformRun["counts"]>; compact?: boolean }) {
  return (
    <dl className={compact ? "terraform-counts-compact" : "terraform-counts"}>
      {countKeys.map((key) => (
        <div key={key}>
          <dt>{countLabels[key]}</dt>
          <dd>{counts[key].toLocaleString()}</dd>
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

      <p className="notice terraform-note">
        Preview uses the current workspace in this initialized folder. Terraform may contact the configured
        backend and cloud services and run installed provider code. HCP Terraform remote runs are not supported.
      </p>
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
          <div>
            <h2 id="terraform-latest">Latest preview</h2>
            <p>Only the outcome, change counts, and timing are saved.</p>
          </div>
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
              <div>
                <h3 className={outcome.warning ? "warning-text" : undefined}>{outcome.label}</h3>
                <p>{outcome.detail}</p>
              </div>
              <RunTime value={latest.finished_at} />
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
          <ol className="terraform-history">
            {earlier.map((run) => (
              <li key={run.id}>
                <strong className={outcomes[run.outcome].warning ? "warning-text" : undefined}>{outcomes[run.outcome].label}</strong>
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
