import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { App } from "./App";
import { desktop } from "./desktop";

vi.mock("./desktop", () => ({
  desktop: {
    getStartupState: vi.fn(),
    listProjects: vi.fn(),
    getProjectAgentSharing: async () => false,
    listSnapshots: vi.fn(),
    getProjectNote: vi.fn(),
    getProjectActivity: vi.fn(),
    onSessionsChanged: async () => () => undefined,
    onPlanningChanged: async () => () => undefined,
    getProjectPlan: async () => ({ tasks: [], milestones: [] }),
    onSnapshotCaptured: vi.fn(),
    getTerraformCheck: async () => null,
    onTerraformCheckChanged: async () => () => undefined,
    getGitHistory: vi.fn(),
    getGitChanges: vi.fn(),
    getGitCommitActivity: vi.fn(),
    listOpenPullRequests: vi.fn(),
    listTerraformRuns: vi.fn(),
    listTerraformModules: vi.fn(async () => ({ directories: [""], incomplete: false })),
    getTerraformTopology: vi.fn(),
    getTerraformTarget: vi.fn(),
  },
}));

const project = { id: "demo", name: "Demo", root_path: "D:\\projects\\demo", trusted: true };

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(desktop.getStartupState).mockResolvedValue({ available: false, enabled: false });
  vi.mocked(desktop.listProjects).mockResolvedValue([project]);
  vi.mocked(desktop.listSnapshots).mockResolvedValue([]);
  vi.mocked(desktop.getProjectNote).mockResolvedValue(null);
  vi.mocked(desktop.getProjectActivity).mockResolvedValue({
    checked_at: "2026-12-09T12:00:00Z",
    status: { kind: "idle" },
  });
  vi.mocked(desktop.onSnapshotCaptured).mockResolvedValue(vi.fn());
  vi.mocked(desktop.listTerraformRuns).mockResolvedValue([]);
  vi.mocked(desktop.listTerraformModules).mockResolvedValue({ directories: [""], incomplete: false });
  vi.mocked(desktop.getTerraformTarget).mockResolvedValue({ directory: "", selected: false, available: true });
});

afterEach(cleanup);

function launch() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={client}><App /></QueryClientProvider>);
}

it("starts the pull request feed even when the local Git graph cannot load", async () => {
  vi.mocked(desktop.getGitHistory).mockRejectedValue(new Error("Git history unavailable"));
  vi.mocked(desktop.getGitChanges).mockRejectedValue(new Error("Git changes unavailable"));
  vi.mocked(desktop.getGitCommitActivity).mockRejectedValue(new Error("Commit counts unavailable"));
  vi.mocked(desktop.listOpenPullRequests).mockResolvedValue({
    pull_requests: [], next_cursor: null, unavailable: null,
  });
  const user = userEvent.setup();
  launch();

  await user.click(await screen.findByRole("button", { name: "Git" }));

  expect(await screen.findByText("Git history unavailable")).toBeTruthy();
  expect(await screen.findByText("Commit counts unavailable")).toBeTruthy();
  expect(desktop.listOpenPullRequests).toHaveBeenCalledWith(project.id, null);
});

it("loads Terraform topology separately from saved previews", async () => {
  vi.mocked(desktop.listTerraformRuns).mockRejectedValue(new Error("Preview history unavailable"));
  vi.mocked(desktop.getTerraformTopology).mockRejectedValue(new Error("Topology unavailable"));
  const user = userEvent.setup();
  launch();

  await user.click(await screen.findByRole("button", { name: "Terraform" }));

  await waitFor(() => expect(desktop.getTerraformTopology).toHaveBeenCalledWith(project.id, null));
  expect(await screen.findByText("Preview history unavailable")).toBeTruthy();
});
