import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { desktop } from "../desktop";
import type { MonitorRecord, Project } from "../desktop";

vi.mock("../desktop", () => ({
  desktop: {
    getStartupState: async () => ({ available: false, enabled: false }),
    listProjects: vi.fn(),
    getProjectAgentSharing: async () => false,
    listSnapshots: vi.fn(),
    onSessionsChanged: async () => () => undefined,
    onPlanningChanged: async () => () => undefined,
    getProjectPlan: async () => ({ tasks: [], milestones: [] }),
    onSnapshotCaptured: vi.fn(),
    getTerraformCheck: async () => null,
    onTerraformCheckChanged: async () => () => undefined,
    listMonitorHistory: vi.fn(),
    checkMonitors: vi.fn(),
    getLocalHealth: vi.fn(),
    setLocalHealth: vi.fn(),
    onMonitorsChecked: vi.fn(),
  },
}));

const project: Project = {
  id: "project",
  name: "example-repo",
  root_path: "C:\\projects\\example-repo",
  trusted: true,
};
const healthy: MonitorRecord = {
  name: "Local API",
  kind: "http",
  status: "healthy",
  checked_at: "2026-11-27T12:00:00Z",
  http_status: 200,
  latency_ms: 5,
};
const unhealthy: MonitorRecord = {
  ...healthy,
  status: "unhealthy",
  checked_at: "2026-11-27T12:01:00Z",
  http_status: 503,
};
const processCheck: MonitorRecord = {
  name: "Worker",
  kind: "process",
  status: "unavailable",
  checked_at: "2026-11-27T12:01:00Z",
  http_status: null,
  latency_ms: null,
};

async function launch() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: 10_000 } } });
  render(
    <QueryClientProvider client={client}>
      <App />
    </QueryClientProvider>,
  );
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Monitoring" }));
  return user;
}

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(desktop.listProjects).mockResolvedValue([project]);
  vi.mocked(desktop.listSnapshots).mockResolvedValue([]);
  vi.mocked(desktop.onSnapshotCaptured).mockResolvedValue(vi.fn());
  vi.mocked(desktop.listMonitorHistory).mockResolvedValue([]);
  vi.mocked(desktop.getLocalHealth).mockResolvedValue(null);
  vi.mocked(desktop.onMonitorsChecked).mockResolvedValue(vi.fn());
});

afterEach(cleanup);

describe("project monitoring", () => {
  it("saves an explicitly declared loopback endpoint and allows changing it", async () => {
    vi.mocked(desktop.setLocalHealth).mockResolvedValue(null);
    const user = await launch();
    const input = await screen.findByRole("textbox", { name: "Local health URL" });
    expect((input as HTMLInputElement).value).toBe("");
    expect(desktop.setLocalHealth).not.toHaveBeenCalled();
    await user.type(input, "http://127.0.0.1:3000/ready");
    await user.click(screen.getByRole("button", { name: "Save health check" }));
    await screen.findByText("Local health check saved.");
    expect(desktop.setLocalHealth).toHaveBeenNthCalledWith(1, project.id, "http://127.0.0.1:3000/ready", null);
    await user.clear(input);
    await user.type(input, "http://127.0.0.1:3001/ready");
    await user.click(screen.getByRole("button", { name: "Save health check" }));
    await waitFor(() => expect(desktop.setLocalHealth).toHaveBeenNthCalledWith(2, project.id, "http://127.0.0.1:3001/ready", "http://127.0.0.1:3000/ready"));
  });

  it("keeps both HTTP and process results visible without allowing checks for an untrusted folder", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([{ ...project, trusted: false }]);
    vi.mocked(desktop.listMonitorHistory).mockResolvedValue([unhealthy, processCheck, healthy]);
    await launch();

    const latest = await screen.findByRole("region", { name: "Latest results" });
    expect(within(latest).getAllByText("Local API")).toHaveLength(1);
    expect(within(latest).getByText("HTTP 503")).toBeTruthy();
    expect(within(latest).getByText("5 ms")).toBeTruthy();
    expect(within(latest).getByText("Unavailable")).toBeTruthy();
    expect(within(latest).queryByText("HTTP 200")).toBeNull();
    expect(within(screen.getByRole("region", { name: "Check history" })).getByText("HTTP 200")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Check now" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("reads saved results after a manual check even if the desktop event does not arrive", async () => {
    vi.mocked(desktop.checkMonitors).mockImplementation(async () => {
      vi.mocked(desktop.listMonitorHistory).mockResolvedValue([healthy]);
      return 1;
    });
    const user = await launch();
    await user.click(screen.getByRole("button", { name: "Check now" }));
    expect(desktop.checkMonitors).toHaveBeenCalledWith(project.id);
    const latest = await screen.findByRole("region", { name: "Latest results" });
    expect(await within(latest).findByText("HTTP 200")).toBeTruthy();
    expect(screen.getByText("1 check recorded.")).toBeTruthy();
  });

  it("describes process presence without claiming application health", async () => {
    vi.mocked(desktop.listMonitorHistory).mockResolvedValue([
      { ...processCheck, status: "healthy" },
      { ...processCheck, name: "Background service", status: "unhealthy" },
    ]);
    await launch();
    const latest = await screen.findByRole("region", { name: "Latest results" });
    expect(await within(latest).findByText("Running")).toBeTruthy();
    expect(within(latest).getByText("Not running")).toBeTruthy();
  });

  it("explains the project config location after a check finds no monitors", async () => {
    vi.mocked(desktop.checkMonitors).mockResolvedValue(0);
    const user = await launch();
    await user.click(screen.getByRole("button", { name: "Check now" }));
    expect(await screen.findByText("No checks configured.")).toBeTruthy();
    expect(within(screen.getByRole("region", { name: "Configure checks" })).getByText(".devpulse/monitors.json")).toBeTruthy();
  });

  it("keeps saved history readable when a manual check fails", async () => {
    vi.mocked(desktop.listMonitorHistory).mockResolvedValue([healthy]);
    vi.mocked(desktop.checkMonitors).mockRejectedValue(new Error("Monitor configuration is invalid."));
    const user = await launch();
    await user.click(screen.getByRole("button", { name: "Check now" }));
    expect((await screen.findByRole("alert")).textContent).toContain("invalid");
    const history = screen.getByRole("region", { name: "Check history" });
    expect(within(history).getByText("HTTP 200")).toBeTruthy();
  });

  it("replaces an in-flight history read only for events from the selected project", async () => {
    let finishStale: (results: MonitorRecord[]) => void = () => undefined;
    const stale = new Promise<MonitorRecord[]>((resolve) => { finishStale = resolve; });
    vi.mocked(desktop.listMonitorHistory).mockReturnValueOnce(stale).mockResolvedValue([healthy]);
    await launch();
    await waitFor(() => expect(desktop.listMonitorHistory).toHaveBeenCalledTimes(1));
    const notify = vi.mocked(desktop.onMonitorsChecked).mock.calls[0][0];
    await act(async () => notify("another-project"));
    expect(desktop.listMonitorHistory).toHaveBeenCalledTimes(1);
    await act(async () => notify(project.id));
    const latest = await screen.findByRole("region", { name: "Latest results" });
    expect(await within(latest).findByText("HTTP 200")).toBeTruthy();
    await act(async () => finishStale([]));
    expect(within(latest).getByText("HTTP 200")).toBeTruthy();
  });

  it("always offers setup help beside the results, even before any check exists", async () => {
    await launch();
    const latest = await screen.findByRole("region", { name: "Latest results" });
    expect(await within(latest).findByText("No saved checks yet.")).toBeTruthy();
    const setup = screen.getByRole("region", { name: "Configure checks" });
    expect(within(setup).getByText(".devpulse/monitors.json")).toBeTruthy();
    expect(within(setup).getByText("Up to 8 checks per project.")).toBeTruthy();
    expect(within(setup).getByText("HTTP checks accept local addresses only.")).toBeTruthy();
    expect(within(setup).getByText("Process checks take an executable name, not a path.")).toBeTruthy();
    const summary = screen.getByLabelText("Monitor summary");
    expect(within(summary).getByText("Checks")).toBeTruthy();
  });

  it("copies a valid example manifest", async () => {
    const user = await launch();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await user.click(await screen.findByRole("button", { name: "Copy example" }));
    expect(writeText).toHaveBeenCalledTimes(1);
    const manifest = JSON.parse(writeText.mock.calls[0][0]);
    expect(manifest.checks.map((check: { kind: string }) => check.kind)).toEqual(["http", "process"]);
    expect(manifest.checks[0].url).toMatch(/^http:\/\/127\.0\.0\.1:\d+\//);
    expect(await screen.findByRole("button", { name: "Copied" })).toBeTruthy();
  });

  it("says so when the example cannot be copied", async () => {
    const user = await launch();
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: vi.fn().mockRejectedValue(new Error("denied")) }, configurable: true,
    });
    await user.click(await screen.findByRole("button", { name: "Copy example" }));
    expect(await screen.findByRole("button", { name: "Copy failed" })).toBeTruthy();
  });

  it("marks each result with a status dot tone", async () => {
    vi.mocked(desktop.listMonitorHistory).mockResolvedValue([unhealthy, processCheck]);
    await launch();
    const latest = await screen.findByRole("region", { name: "Latest results" });
    const tones = within(latest).getAllByRole("listitem").map((item) => item.getAttribute("data-tone"));
    expect(tones).toEqual(["bad", "warn"]);
  });

  it("reads scheduled results saved while Monitoring was closed", async () => {
    vi.mocked(desktop.listMonitorHistory).mockResolvedValue([healthy]);
    const user = await launch();
    const latest = await screen.findByRole("region", { name: "Latest results" });
    expect(await within(latest).findByText("HTTP 200")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Overview" }));
    vi.mocked(desktop.listMonitorHistory).mockResolvedValue([unhealthy, healthy]);
    await user.click(screen.getByRole("button", { name: "Monitoring" }));
    const reopened = await screen.findByRole("region", { name: "Latest results" });
    expect(await within(reopened).findByText("HTTP 503")).toBeTruthy();
  });
});
