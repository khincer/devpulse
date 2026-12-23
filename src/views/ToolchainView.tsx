import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { CliToolStatus } from "../desktop";
import { ErrorNotice, Icon, SummaryTiles } from "../ui";
import { ToolIcon } from "./ProviderIcons";

function formatProbeState(state: CliToolStatus["auth_state"]): string {
  if (state === "available") return "Available";
  if (state === "unavailable") return "Unavailable";
  if (state === "not_checked") return "Not checked";
  return "Check failed";
}

const authTone = (state: CliToolStatus["auth_state"]) => (state === "available" ? "ok" : state === "unavailable" || state === "failed" ? "bad" : undefined);

function ToolCard({ tool }: { tool: CliToolStatus }) {
  const found = Boolean(tool.path);
  return (
    <li className="tool-card" data-state={found ? "found" : "missing"}>
      <div className="tool-card-top">
        <span className="tool-logo"><ToolIcon name={tool.name} /></span>
        <div>
          <strong>{tool.name}</strong>
          <span className="tool-version">{tool.version ? `v${tool.version}` : found ? formatProbeState(tool.version_state) : "Not found on PATH"}</span>
        </div>
        {found
          ? <span className="status-pill" data-tone={authTone(tool.auth_state)}>Auth: {formatProbeState(tool.auth_state)}</span>
          : <span className="status-pill" data-tone="warn">Not found</span>}
      </div>
      {found ? <code className="tool-path" title={tool.path ?? undefined}>{tool.path}</code>
        : <span className="section-note">Install it and probe again.</span>}
    </li>
  );
}

/** Command-line tools resolved from PATH, as the body of the Toolchain settings tab. */
export function ToolchainView() {
  const tools = useQuery({
    queryKey: ["toolchain"],
    queryFn: desktop.listToolchain,
    staleTime: 60_000,
  });
  return (
    <>
      <ErrorNotice error={tools.error} />
      {tools.isPending ? <p className="section-note" role="status">Probing local tools…</p> : null}
      {tools.data && (
        <SummaryTiles label="Toolchain summary" tiles={[
          { label: "Tools on PATH", value: tools.data.filter((tool) => tool.path).length },
          { label: "Not found", value: tools.data.filter((tool) => !tool.path).length, tone: "warn" },
          { label: "Auth probed OK", value: tools.data.filter((tool) => tool.auth_state === "available").length, tone: "ok" },
        ]} />
      )}
      <div className="section-bar">
        <div>
          <h2 id="tools-heading">CLI inventory</h2>
          <p className="section-note">Tools resolved from Windows PATH. Authentication stays unchecked when no safe local probe exists.</p>
        </div>
        <button type="button" className="button secondary" disabled={tools.isFetching} onClick={() => void tools.refetch()}>
          <Icon name="refresh" size={16} /> Probe tools
        </button>
      </div>
      {tools.data?.length ? (
        <ul className="tool-cards" aria-labelledby="tools-heading">
          {tools.data.map((tool) => <ToolCard key={tool.name} tool={tool} />)}
        </ul>
      ) : tools.data ? <p className="section-note">No tools were reported.</p> : null}
    </>
  );
}
