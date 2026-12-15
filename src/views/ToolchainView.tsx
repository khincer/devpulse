import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { CliToolStatus } from "../desktop";
import { ErrorNotice, Icon, SummaryTiles } from "../ui";

function formatProbeState(state: CliToolStatus["auth_state"]): string {
  if (state === "available") return "Available";
  if (state === "unavailable") return "Unavailable";
  if (state === "not_checked") return "Not checked";
  return "Check failed";
}

export function ToolchainView({ embedded = false }: { embedded?: boolean }) {
  const Title = embedded ? "h2" : "h1";
  const tools = useQuery({
    queryKey: ["toolchain"],
    queryFn: desktop.listToolchain,
    staleTime: 60_000,
  });
  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <p className="eyebrow">Local system</p>
          <Title>Toolchain</Title>
          <p>Inspect command-line tools resolved from Windows PATH.</p>
        </div>
        <button type="button" className="button secondary" disabled={tools.isFetching} onClick={() => void tools.refetch()}>
          <Icon name="refresh" size={16} /> Probe tools
        </button>
      </header>
      <ErrorNotice error={tools.error} />
      {tools.isPending ? <p className="section-note" role="status">Probing local tools…</p> : null}
      {tools.data && (
        <SummaryTiles label="Toolchain summary" tiles={[
          { label: "Tools on PATH", value: tools.data.filter((tool) => tool.path).length },
          { label: "Not found", value: tools.data.filter((tool) => !tool.path).length, tone: "warn" },
          { label: "Auth probed OK", value: tools.data.filter((tool) => tool.auth_state === "available").length, tone: "ok" },
        ]} />
      )}
      {tools.data && (
        <section className="panel inventory-panel" aria-labelledby="tools-heading">
          <div className="panel-heading">
            <div>
              <h2 id="tools-heading">CLI inventory</h2>
              <p>Authentication remains unchecked when no safe local probe is available.</p>
            </div>
          </div>
          {tools.data.length ? (
            <div className="table-scroll" tabIndex={0} role="region" aria-label="CLI inventory table">
              <table className="tools">
                <thead>
                  <tr><th scope="col">Tool</th><th scope="col">Version</th><th scope="col">Authentication</th></tr>
                </thead>
                <tbody>
                  {tools.data.map((tool) => (
                    <tr key={tool.name}>
                      <th scope="row">
                        <strong>{tool.name}</strong>
                        <code>{tool.path ?? "Not found on PATH"}</code>
                      </th>
                      <td>{tool.version ?? formatProbeState(tool.version_state)}</td>
                      <td>{formatProbeState(tool.auth_state)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : <p className="section-note">No tools were reported.</p>}
        </section>
      )}
    </>
  );
}
