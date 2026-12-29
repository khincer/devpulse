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

function ToolRow({ tool }: { tool: CliToolStatus }) {
  const found = Boolean(tool.path);
  return (
    <li className="tool-row" data-state={found ? "found" : "missing"}>
      <ToolIcon name={tool.name} />
      <div className="tool-name">
        <strong>{tool.name}</strong>
        {found ? <span>{tool.version ? `v${tool.version}` : `Version: ${formatProbeState(tool.version_state)}`}</span> : null}
      </div>
      {found ? <code>{tool.path}</code> : <span className="tool-help">Install it and probe again.</span>}
      {found
        ? <span className="status-pill" data-tone={authTone(tool.auth_state)}>Auth: {formatProbeState(tool.auth_state)}</span>
        : <span className="status-pill" data-tone="warn">Not found</span>}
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
      {tools.data?.length ? (
        <SummaryTiles label="Toolchain summary" tiles={[
          { label: "Tools on PATH", value: tools.data.filter((tool) => tool.path).length },
          { label: "Not found", value: tools.data.filter((tool) => !tool.path).length, tone: "warn" },
          { label: "Auth probed OK", value: tools.data.filter((tool) => tool.auth_state === "available").length, tone: "ok" },
        ]} />
      ) : null}
      <section className="panel" aria-labelledby="tools-heading">
        <div className="panel-heading">
          <div>
            <h2 id="tools-heading">CLI inventory</h2>
            <p>Tools resolved from Windows PATH. Authentication stays unchecked when no safe local probe exists.</p>
          </div>
          <button type="button" className="button secondary compact" disabled={tools.isFetching} onClick={() => void tools.refetch()}>
            <Icon name="refresh" size={16} /> Probe tools
          </button>
        </div>
        {tools.isError ? <div className="request-error"><ErrorNotice error={tools.error} /></div> : null}
        {tools.isPending ? <p className="section-note" role="status">Probing local tools…</p> : null}
        {tools.data?.length ? (
          <ul className="tool-list" aria-labelledby="tools-heading">
            {tools.data.map((tool) => <ToolRow key={tool.name} tool={tool} />)}
          </ul>
        ) : tools.data ? <p className="section-note">No tools were reported.</p> : null}
      </section>
    </>
  );
}
