import { useId } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { CodexConnection } from "../desktop";
import { ErrorNotice } from "../ui";
import { ToolIcon } from "./ProviderIcons";

type Props = {
  getState: () => Promise<CodexConnection>;
  connect: () => Promise<CodexConnection>;
  disconnect: () => Promise<CodexConnection>;
};

export const codexConnectionKey = ["codex-connection"] as const;

const summaries: Record<CodexConnection, string> = {
  connected: "Connected",
  not_connected: "Not connected",
  stale: "Connected to a different Devpulse install",
  codex_missing: "Codex was not found on PATH. Install the Codex CLI, then reopen this page.",
  helper_missing: "The Devpulse MCP helper was not found next to the app. Reinstall Devpulse.",
};

const manualCommand = 'codex mcp add devpulse -- "C:\\path\\to\\devpulse-mcp.exe"';

export function CodexConnectionSetting({ getState, connect, disconnect }: Props) {
  const client = useQueryClient();
  const headingId = useId();
  const state = useQuery({ queryKey: codexConnectionKey, queryFn: getState, retry: false });
  const update = useMutation({
    mutationFn: (action: "connect" | "disconnect") => (action === "connect" ? connect() : disconnect()),
    onMutate: () => client.cancelQueries({ queryKey: codexConnectionKey }),
    onSuccess: (next) => client.setQueryData(codexConnectionKey, next),
  });
  const current = state.data;
  const action = current === "connected" ? { label: "Disconnect", run: "disconnect" as const }
    : current === "not_connected" ? { label: "Connect to Codex", run: "connect" as const }
    : current === "stale" ? { label: "Reconnect", run: "connect" as const }
    : undefined;

  return (
    <section className="panel" aria-labelledby={headingId}>
      <div className="panel-heading">
        <div className="heading-with-logo">
          <span className="tool-logo"><ToolIcon name="codex" /></span>
          <div>
            <p className="eyebrow">Agents</p>
            <h2 id={headingId}>Codex connection</h2>
          </div>
        </div>
        {action ? (
          <button type="button" className={action.run === "connect" ? "button primary" : "button secondary"}
            disabled={update.isPending} onClick={() => update.mutate(action.run)}>
            {update.isPending ? "Working…" : action.label}
          </button>
        ) : null}
      </div>
      <div className="settings-body">
        <p role="status">
          {state.isPending ? "Checking Codex…" : state.isError ? "Codex status is unavailable." : summaries[current!]}
        </p>
        <p className="settings-hint">
          Lets local Codex tasks read the status of projects you share. Each project still needs
          <strong> Share status with agents</strong> turned on in its Overview.
        </p>
        <ErrorNotice error={state.error ?? update.error} />
        {update.isError || current === "codex_missing" ? (
          <p className="settings-hint">
            Or register it yourself: <code>{manualCommand}</code>
          </p>
        ) : null}
      </div>
    </section>
  );
}
