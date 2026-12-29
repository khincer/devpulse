import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { TerraformTopology } from "./TerraformTopology";
import type { TerraformTopologyData } from "./TerraformTopology";

const project = { id: "test-project", root_path: "D:\\projects\\one", trusted: true };
const graph = {
  nodes: [
    { address: "example_service.main", kind: "resource" },
    { address: "module.identity", kind: "module" },
  ],
  dependencies: [{ dependent: "example_service.main", dependency: "module.identity" }],
  warnings: [],
} satisfies TerraformTopologyData;

function launch(
  loadTopology: (projectId: string, moduleDir: string | null) => Promise<TerraformTopologyData>,
  selected = project,
  discoverModules: () => Promise<{ directories: string[]; incomplete: boolean }>
    = async () => ({ directories: [""], incomplete: false }),
) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <TerraformTopology project={selected} loadTopology={loadTopology} discoverModules={discoverModules} />
    </QueryClientProvider>,
  );
}

afterEach(cleanup);

it("shows configured dependencies in a graph and in a keyboard-accessible list", async () => {
  launch(async () => graph);
  expect(await screen.findByRole("img", { name: "Configuration dependency graph" })).toBeTruthy();
  const list = screen.getByRole("button", { name: "Dependency list" });
  list.focus();
  await userEvent.setup().keyboard("{Enter}");
  expect(list.getAttribute("aria-expanded")).toBe("true");
  expect(screen.getByText("Depends on module.identity")).toBeTruthy();
});

it("lets the keyboard reach the graph's own scroll area", async () => {
  launch(async () => graph);
  const area = await screen.findByRole("region", { name: "Dependency graph, scrollable" });
  expect(area.tabIndex).toBe(0);
  expect(within(area).getByRole("img", { name: "Configuration dependency graph" })).toBeTruthy();
});

it("says that work is still in progress while it reads the configuration", async () => {
  let find!: (modules: { directories: string[]; incomplete: boolean }) => void;
  launch(() => new Promise(() => undefined), project, () => new Promise((resolve) => { find = resolve; }));
  expect(screen.getByText("Finding Terraform configuration…")).toBeTruthy();
  find({ directories: [""], incomplete: false });
  expect(await screen.findByText("Reading configuration…")).toBeTruthy();
});

it("automatically opens the first discovered module and switches to another", async () => {
  launch(async (_, moduleDir) => ({
    ...graph,
    nodes: [{ address: `service.${moduleDir === "infra/prod" ? "prod" : "staging"}`, kind: "resource" }],
    dependencies: [],
  }), project, async () => ({ directories: ["infra/prod", "infra/staging"], incomplete: false }));
  expect((await screen.findAllByText("service.prod")).length).toBeGreaterThan(0);
  await userEvent.setup().selectOptions(screen.getByLabelText("Module directory"), "infra/staging");
  expect((await screen.findAllByText("service.staging")).length).toBeGreaterThan(0);
});

it("reports an incomplete discovery without claiming Terraform is absent", async () => {
  launch(async () => graph, project, async () => ({ directories: [], incomplete: true }));
  expect(await screen.findByText(/could not scan the entire project/i)).toBeTruthy();
  expect(screen.queryByText(/no Terraform configuration found/i)).toBeNull();
});

it("keeps the dependency list available when the diagram is too large", async () => {
  const nodes: TerraformTopologyData["nodes"] = Array.from({ length: 70 }, (_, position) => ({
    address: `example_service.instance_${position}`,
    kind: "resource",
  }));
  launch(async () => ({ nodes, dependencies: [], warnings: [] }));
  expect(await screen.findByText(/too large to draw/)).toBeTruthy();
  expect(screen.queryByRole("img")).toBeNull();
  expect(screen.getByText("example_service.instance_69")).toBeTruthy();
});

it("does not discover or load Terraform for an untrusted folder", async () => {
  const loadTopology = vi.fn(async () => graph);
  const discover = vi.fn(async () => ({ directories: [""], incomplete: false }));
  launch(loadTopology, { ...project, trusted: false }, discover);
  expect(await screen.findByText(/Trust this folder to read/)).toBeTruthy();
  expect(discover).not.toHaveBeenCalled();
  expect(loadTopology).not.toHaveBeenCalled();
});

it("summarises the declarations it found as count pills", async () => {
  launch(async () => ({
    nodes: [
      { address: "a.one", kind: "resource" }, { address: "a.two", kind: "resource" },
      { address: "data.b.one", kind: "data_source" }, { address: "module.c", kind: "module" },
    ],
    dependencies: [], warnings: [],
  }));
  const counts = await screen.findByRole("group", { name: "Declaration counts" });
  expect(within(counts).getByText("2 resources")).toBeTruthy();
  expect(within(counts).getByText("1 data source")).toBeTruthy();
  expect(within(counts).getByText("1 module")).toBeTruthy();
});

it("shows zero counts and a clear empty state when nothing is declared", async () => {
  launch(async () => ({ nodes: [], dependencies: [], warnings: [] }));
  const counts = await screen.findByRole("group", { name: "Declaration counts" });
  expect(within(counts).getByText("0 resources")).toBeTruthy();
  expect(within(counts).getByText("0 data sources")).toBeTruthy();
  expect(within(counts).getByText("0 modules")).toBeTruthy();
  expect(screen.getByText("No declarations found")).toBeTruthy();
  expect(screen.getByText("No resources, data sources, or modules were found in this directory.")).toBeTruthy();
});

it("does not show a directory picker for a single discovered module", async () => {
  launch(async () => graph);
  await screen.findByRole("img");
  expect(screen.queryByLabelText("Module directory")).toBeNull();
});

it("keeps partial results usable and says that the scan is incomplete", async () => {
  launch(async () => graph, project, async () => ({ directories: ["live/shared", "live/staging"], incomplete: true }));
  expect(await screen.findByText(/^Scan incomplete\./)).toBeTruthy();
  expect(await screen.findByRole("img", { name: "Configuration dependency graph" })).toBeTruthy();
  expect(screen.getByLabelText<HTMLSelectElement>("Module directory").options).toHaveLength(2);
});

it("only claims that nothing exists after a complete scan", async () => {
  launch(async () => graph, project, async () => ({ directories: [], incomplete: false }));
  expect(await screen.findByText("No Terraform configuration found.")).toBeTruthy();
  expect(screen.queryByText(/Scan incomplete/)).toBeNull();
});

it("names the selected directory above its dependency graph", async () => {
  launch(async () => graph, project, async () => ({ directories: ["live/shared", "live/staging"], incomplete: false }));
  const diagram = await screen.findByRole("img", { name: "Configuration dependency graph" });
  const directory = screen.getByText("live/shared", { selector: "code" });
  expect(directory.compareDocumentPosition(diagram) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  await userEvent.setup().selectOptions(screen.getByLabelText("Module directory"), "live/staging");
  expect(await screen.findByText("live/staging", { selector: "code" })).toBeTruthy();
});

it("says that JSON configuration was found but not read", async () => {
  launch(async () => ({ nodes: [], dependencies: [], warnings: ["unsupported_files"] }));
  expect(await screen.findByText("Terraform JSON and override files were not read.")).toBeTruthy();
  expect(screen.queryByText("No declarations found")).toBeNull();
});
