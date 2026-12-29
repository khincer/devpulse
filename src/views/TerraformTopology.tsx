import { useId, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ErrorNotice } from "../ui";
import { directoryName, terraformTargetKey, useTerraformModules } from "./terraformDirectories";
import "./TerraformTopology.css";

const warningCopy = {
  unsupported_files: "Terraform JSON and override files were not read.",
  unreadable_file: "Some files could not be read safely.",
  invalid_syntax: "Some files could not be parsed as native Terraform configuration.",
  unsupported_declaration: "Some declarations are not shown.",
  duplicate_declaration: "Duplicate declarations were omitted.",
  input_limit: "The configuration exceeded the read limit. Only part of it is shown.",
  graph_limit: "The configuration exceeded the graph limit. Only part of it is shown.",
} as const;

const kindCopy = {
  resource: "Resource",
  data_source: "Data source",
  module: "Module",
} as const;

type TopologyNode = { address: string; kind: keyof typeof kindCopy };
type TopologyEdge = { dependent: string; dependency: string };

export type TerraformTopologyData = {
  nodes: readonly TopologyNode[];
  dependencies: readonly TopologyEdge[];
  warnings: readonly (keyof typeof warningCopy)[];
};

type Point = { x: number; y: number };
type PositionedNode = TopologyNode & Point;
type Layout = {
  nodes: PositionedNode[];
  edges: { from: PositionedNode; to: PositionedNode }[];
  width: number;
  height: number;
};

const nodeWidth = 230;
const nodeHeight = 48;
const pad = 14;
const columnGap = 62;
const rowGap = 14;

function dependenciesByAddress(dependencies: readonly TopologyEdge[]) {
  const byAddress = new Map<string, string[]>();
  for (const edge of dependencies) {
    const group = byAddress.get(edge.dependent) ?? [];
    group.push(edge.dependency);
    byAddress.set(edge.dependent, group);
  }
  return byAddress;
}

function layoutGraph(data: TerraformTopologyData): Layout | "size" | "cycle" {
  if (data.nodes.length > 60 || data.dependencies.length > 140) return "size";

  const dependencies = dependenciesByAddress(data.dependencies);
  const dependents = new Map<string, string[]>();
  const remaining = new Map<string, number>();
  const ranks = new Map<string, number>();
  const ready: string[] = [];
  for (const node of data.nodes) {
    const parents = dependencies.get(node.address) ?? [];
    remaining.set(node.address, parents.length);
    ranks.set(node.address, 0);
    if (parents.length === 0) ready.push(node.address);
    for (const parent of parents) {
      const group = dependents.get(parent) ?? [];
      group.push(node.address);
      dependents.set(parent, group);
    }
  }

  for (let index = 0; index < ready.length; index++) {
    const address = ready[index];
    for (const dependent of dependents.get(address) ?? []) {
      ranks.set(dependent, Math.max(ranks.get(dependent) ?? 0, (ranks.get(address) ?? 0) + 1));
      const next = (remaining.get(dependent) ?? 0) - 1;
      remaining.set(dependent, next);
      if (next === 0) ready.push(dependent);
    }
  }
  if (ready.length !== data.nodes.length) return "cycle";

  const rowsPerRank = new Map<number, number>();
  const positioned = new Map<string, PositionedNode>();
  let columns = 0;
  let rows = 0;
  for (const node of data.nodes) {
    const rank = ranks.get(node.address) ?? 0;
    const row = rowsPerRank.get(rank) ?? 0;
    columns = Math.max(columns, rank + 1);
    rows = Math.max(rows, row + 1);
    rowsPerRank.set(rank, row + 1);
    positioned.set(node.address, {
      ...node,
      x: pad + rank * (nodeWidth + columnGap),
      y: pad + row * (nodeHeight + rowGap),
    });
  }
  if (columns > 12) return "size";

  return {
    nodes: Array.from(positioned.values()),
    edges: data.dependencies.flatMap(({ dependent, dependency }) => {
      const from = positioned.get(dependency);
      const to = positioned.get(dependent);
      return from && to ? [{ from, to }] : [];
    }),
    width: pad * 2 + columns * nodeWidth + (columns - 1) * columnGap,
    height: pad * 2 + rows * nodeHeight + (rows - 1) * rowGap,
  };
}

function shorten(address: string) {
  const characters = Array.from(address);
  return characters.length > 30 ? characters.slice(0, 29).join("") + "…" : address;
}

function DependencyDiagram({ layout }: { layout: Layout }) {
  const arrow = useId();
  return (
    <div className="terraform-topology-scroll" role="region" aria-label="Dependency graph, scrollable" tabIndex={0}>
      <svg role="img" aria-label="Configuration dependency graph" width={layout.width} height={layout.height}>
        <defs>
          <marker id={arrow} viewBox="0 0 8 8" refX="7" refY="4" markerWidth="6" markerHeight="6" orient="auto">
            <path className="terraform-topology-arrow" d="M0 0L8 4L0 8Z" />
          </marker>
        </defs>
        {layout.edges.map(({ from, to }) => {
          const x = from.x + nodeWidth;
          const end = to.x - 3;
          const y = from.y + nodeHeight / 2;
          const targetY = to.y + nodeHeight / 2;
          const bend = (x + end) / 2;
          return (
            <path
              className="terraform-topology-edge"
              key={JSON.stringify([from.address, to.address])}
              d={`M${x} ${y}C${bend} ${y} ${bend} ${targetY} ${end} ${targetY}`}
              markerEnd={`url(#${arrow})`}
            />
          );
        })}
        {layout.nodes.map((node) => (
          <g className="terraform-topology-node" key={node.address} transform={`translate(${node.x} ${node.y})`}>
            <title>{node.address}</title>
            <rect rx="5" width={nodeWidth} height={nodeHeight} />
            <text className="terraform-topology-node-kind" x="10" y="17">{kindCopy[node.kind]}</text>
            <text className="terraform-topology-node-address" x="10" y="36">{shorten(node.address)}</text>
          </g>
        ))}
      </svg>
    </div>
  );
}

const countKinds = [
  { kind: "resource", one: "resource", many: "resources" },
  { kind: "data_source", one: "data source", many: "data sources" },
  { kind: "module", one: "module", many: "modules" },
] as const;

function DeclarationCounts({ nodes }: { nodes: readonly TopologyNode[] }) {
  return (
    <div className="terraform-topology-counts" role="group" aria-label="Declaration counts">
      {countKinds.map(({ kind, one, many }) => {
        const count = nodes.filter((node) => node.kind === kind).length;
        return <span key={kind} className="terraform-pill">{count} {count === 1 ? one : many}</span>;
      })}
    </div>
  );
}

function TopologyResult({ data }: { data: TerraformTopologyData }) {
  const listId = useId();
  const [showList, setShowList] = useState<boolean>();
  const layout = data.nodes.length ? layoutGraph(data) : undefined;
  const byAddress = dependenciesByAddress(data.dependencies);
  const expanded = showList ?? typeof layout === "string";
  return (
    <div className="terraform-topology-body">
      {data.warnings.length > 0 && (
        <ul className="terraform-topology-warnings" aria-label="Configuration warnings">
          {data.warnings.map((warning) => <li key={warning}>{warningCopy[warning]}</li>)}
        </ul>
      )}
      {!layout && (
        <div className="terraform-topology-empty">
          <div className="terraform-ghosts" aria-hidden="true"><i /><i /><i /></div>
          {!data.warnings.length && <strong>No declarations found</strong>}
          <p className="terraform-topology-note">
            {data.warnings.length
              ? "No supported declarations could be shown."
              : "No resources, data sources, or modules were found in this directory."}
          </p>
        </div>
      )}
      {layout === "size" && <p className="terraform-topology-note">This graph is too large to draw. Use the dependency list.</p>}
      {layout === "cycle" && <p className="terraform-topology-note">Circular references cannot be drawn. Use the dependency list.</p>}
      {typeof layout === "object" && (
        <>
          <p className="terraform-topology-note">Arrows point from each dependency to the declaration that uses it.</p>
          <DependencyDiagram layout={layout} />
        </>
      )}
      {layout && (
        <div className="terraform-topology-details">
          <button className="button secondary" type="button" aria-controls={listId}
            aria-expanded={expanded} onClick={() => setShowList(!expanded)}>
            Dependency list
          </button>
          <ul id={listId} className="terraform-topology-list" hidden={!expanded}>
            {data.nodes.map(({ address, kind }) => (
              <li key={address}>
                <code>{address}</code> <span>{kindCopy[kind]}</span>
                <p>{byAddress.has(address)
                  ? `Depends on ${byAddress.get(address)?.join(", ")}`
                  : "No direct references shown."}</p>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}

export function TerraformTopology({ project, loadTopology, discoverModules }: {
  project: { id: string; root_path: string; trusted: boolean };
  loadTopology: (projectId: string, moduleDir: string | null) => Promise<TerraformTopologyData>;
  discoverModules: (projectId: string) => Promise<{ directories: string[]; incomplete: boolean }>;
}) {
  const id = useId();
  const [selectedDirectory, setSelectedDirectory] = useState<string>();
  const client = useQueryClient();
  const discovery = useTerraformModules(project, discoverModules);
  const directories = discovery.data?.directories ?? [];
  const directory = selectedDirectory !== undefined && directories.includes(selectedDirectory)
    ? selectedDirectory
    : directories[0];
  const topology = useQuery({
    queryKey: ["terraform-topology", project.id, project.root_path, directory],
    queryFn: () => loadTopology(project.id, directory || null),
    enabled: project.trusted && directory !== undefined,
    retry: false,
  });
  return (
    <section className="panel terraform-topology" aria-labelledby={`${id}-heading`}>
      <div className="panel-heading">
        <div>
          <h2 id={`${id}-heading`}>Configuration dependencies</h2>
          <p>Direct references between declarations, not deployed infrastructure. Module contents are not expanded.</p>
        </div>
        {project.trusted ? (
          <button className="button secondary" type="button" disabled={discovery.isFetching || topology.isFetching}
            onClick={() => {
              void discovery.refetch();
              void client.invalidateQueries({ queryKey: terraformTargetKey(project), exact: true });
              if (directory !== undefined) void topology.refetch();
            }}>
            Rescan project
          </button>
        ) : null}
      </div>
      {!project.trusted ? <p className="section-note">Trust this folder to read its Terraform configuration.</p> : (
        <>
          {directories.length > 0 ? (
            <div className="terraform-topology-toolbar" role="group" aria-label="Module and declaration counts">
              {directories.length > 1 ? (
                <div className="terraform-topology-field">
                  <label htmlFor={`${id}-directory`}>Module directory</label>
                  <select id={`${id}-directory`} value={directory} onChange={(event) => setSelectedDirectory(event.target.value)}>
                    {directories.map((path) => <option key={path} value={path}>{directoryName(path)}</option>)}
                  </select>
                </div>
              ) : null}
              {topology.isSuccess ? <DeclarationCounts nodes={topology.data.nodes} /> : null}
            </div>
          ) : null}
          {discovery.isFetching ? <p className="section-note" role="status">Finding Terraform configuration…</p> : null}
          {discovery.data?.incomplete ? (
            <p className="section-note" role="status">
              <strong>Scan incomplete.</strong> Devpulse could not scan the entire project.
              {directories.length > 0
                ? " The directories it found are listed, and others may be missing."
                : " It has not found any configuration so far, but some may exist."}
            </p>
          ) : null}
          {discovery.isSuccess && !discovery.data.incomplete && directory === undefined ? (
            <p className="section-note">No Terraform configuration found.</p>
          ) : null}
          <ErrorNotice error={discovery.error} />
          {directory !== undefined ? (
            <p className="terraform-topology-directory">Showing <code>{directoryName(directory)}</code></p>
          ) : null}
          {topology.isFetching ? <p className="section-note" role="status">Reading configuration…</p> : null}
          <ErrorNotice error={topology.error} />
          {topology.isSuccess && !topology.isFetching ? <TopologyResult key={directory} data={topology.data} /> : null}
        </>
      )}
    </section>
  );
}
