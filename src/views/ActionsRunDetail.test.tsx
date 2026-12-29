import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { desktop } from "../desktop";
import { ActionsRunDetail } from "./ActionsRunDetail";
import { buildActionsDiagram } from "./actionsDiagram";

vi.mock("../desktop", () => ({ desktop: { getActionsRunDetail: vi.fn() } }));
vi.mock("mermaid", () => ({
  default: { initialize: vi.fn(), render: vi.fn().mockRejectedValue(new Error("Renderer failed")) },
}));

const run = { run_id: "173", attempt: 2, workflow_name: "Publish", pr_number: null };
const maliciousLabel = `<img src=x onerror=alert(1)> ]\nclick j0 "https://example.invalid"`;
const detail = {
  run,
  jobs: [
    { name: maliciousLabel, status: "in_progress", steps: [
      { name: "Roll out", number: 2, status: "in_progress" },
      { name: "Build", number: 1, status: "completed" },
    ] },
    { name: "Verify", status: "queued", steps: [{ name: "Check service", number: 1, status: "queued" }] },
  ],
} satisfies Awaited<ReturnType<typeof desktop.getActionsRunDetail>>;

afterEach(cleanup);

it("uses numbered local labels and observed step order without cross-job edges", () => {
  const diagram = buildActionsDiagram(detail);
  expect(diagram).toContain("Job 1");
  expect(diagram).toContain("Step 1.1");
  expect(diagram).toContain("j0s0 --> j0s1");
  expect(diagram).toContain("class j0s1 active");
  expect(diagram).not.toContain("j0s1 --> j1s0");
  expect(diagram).not.toMatch(/click|Roll out|https:|<img/);
});

it("is accepted by the bundled Mermaid flowchart parser", async () => {
  const { default: mermaid } = await vi.importActual<typeof import("mermaid")>("mermaid");
  mermaid.initialize({ startOnLoad: false, securityLevel: "strict", htmlLabels: false });
  const parsed = await mermaid.parse(buildActionsDiagram(detail));
  expect(parsed && parsed.diagramType).toBe("flowchart-v2");
});

it("shows actual names as text even when Mermaid rendering fails", async () => {
  vi.mocked(desktop.getActionsRunDetail).mockResolvedValue(detail);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const { container } = render(<QueryClientProvider client={client}>
    <ActionsRunDetail selection={{ projectId: "p", runId: run.run_id, attempt: run.attempt }}
      trusted onDismiss={vi.fn()} />
  </QueryClientProvider>);
  expect(await screen.findByText("Diagram unavailable. The job and step list is still available.")).toBeTruthy();
  expect(screen.getByText((value) => value.includes("<img src=x"))).toBeTruthy();
  expect(screen.getByText("Roll out")).toBeTruthy();
  expect(screen.getByText("Build").compareDocumentPosition(screen.getByText("Roll out"))
    & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(container.querySelector("img, a")).toBeNull();
});

it.each([
  ["0 0 412.5 180", "412.5"],
  [" 0,0 412.5 180 ", "412.5"],
  ["0 0 0 180", "100%"],
  ["0 0 wide 180", "100%"],
])("draws the diagram at its own size when viewBox is %j", async (viewBox, width) => {
  const { default: mermaid } = await import("mermaid");
  vi.mocked(mermaid.render).mockResolvedValueOnce({
    svg: `<svg xmlns="http://www.w3.org/2000/svg" width="100%" viewBox="${viewBox}"></svg>`,
    diagramType: "flowchart-v2",
  });
  vi.mocked(desktop.getActionsRunDetail).mockResolvedValue(detail);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const { container } = render(<QueryClientProvider client={client}>
    <ActionsRunDetail selection={{ projectId: "p", runId: run.run_id, attempt: run.attempt }}
      trusted onDismiss={vi.fn()} />
  </QueryClientProvider>);
  await waitFor(() => expect(container.querySelector(".actions-diagram svg")?.getAttribute("width")).toBe(width));
});
