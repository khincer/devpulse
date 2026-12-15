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
) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <TerraformTopology project={selected} loadTopology={loadTopology} />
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

it("loads the root first, then the chosen relative directory", async () => {
  const loadTopology = vi.fn(async () => graph);
  launch(loadTopology);
  expect(await screen.findByRole("img")).toBeTruthy();
  expect(loadTopology).toHaveBeenCalledWith(project.id, null);
  const user = userEvent.setup();
  await user.type(screen.getByLabelText("Module directory"), "infra/staging");
  await user.click(screen.getByRole("button", { name: "Read configuration" }));
  expect(loadTopology).toHaveBeenLastCalledWith(project.id, "infra/staging");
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

it("does not call the loader for an untrusted folder", async () => {
  const loadTopology = vi.fn(async () => graph);
  launch(loadTopology, { ...project, trusted: false });
  expect(await screen.findByText(/Trust this folder to read/)).toBeTruthy();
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

it("offers the directory field and the read button in one toolbar", async () => {
  launch(async () => graph);
  await screen.findByRole("img");
  const toolbar = screen.getByRole("toolbar", { name: "Directory and declaration counts" });
  expect(within(toolbar).getByLabelText("Module directory")).toBeTruthy();
  expect(within(toolbar).getByRole("button", { name: "Read configuration" })).toBeTruthy();
});
