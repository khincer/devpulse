import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { App } from "./App";
import { desktop } from "./desktop";

vi.mock("./desktop", () => ({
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
  },
}));

afterEach(cleanup);

it("reloads snapshot history when a capture event arrives during the initial read", async () => {
  const projectId = "target-project";
  const fresh = {
    id: "new-snapshot",
    project_id: projectId,
    captured_at: "2026-11-25T10:00:00Z",
    git: {
      branch: "new-branch",
      head: null,
      upstream: null,
      ahead: 0,
      behind: 0,
      divergence_known: false,
      staged: 0,
      unstaged: 0,
      untracked: 0,
      conflicted: 0,
    },
  };
  type Snapshots = Awaited<ReturnType<typeof desktop.listSnapshots>>;
  let resolveInitial!: (snapshots: Snapshots) => void;
  const initial = new Promise<Snapshots>((resolve) => { resolveInitial = resolve; });

  vi.mocked(desktop.listProjects).mockResolvedValue([
    { id: projectId, name: "Example", root_path: "C:\\projects\\example", trusted: true },
  ]);
  vi.mocked(desktop.listSnapshots)
    .mockReturnValueOnce(initial)
    .mockResolvedValueOnce([fresh]);
  vi.mocked(desktop.onSnapshotCaptured).mockResolvedValue(vi.fn());
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><App /></QueryClientProvider>);

  await waitFor(() => expect(desktop.listSnapshots).toHaveBeenCalledTimes(1));
  const notify = vi.mocked(desktop.onSnapshotCaptured).mock.calls[0][0];
  await act(() => { notify(projectId); });
  await waitFor(() => expect(desktop.listSnapshots).toHaveBeenCalledTimes(2));
  const header = await screen.findByRole("list", { name: "Latest Git status" });
  const details = () => within(screen.getByRole("group", { name: "Latest snapshot details" }));
  expect(header.textContent).toContain("new-branch");
  expect(details().getByText("new-branch")).toBeTruthy();

  await act(() => { resolveInitial([]); });
  expect(header.textContent).toContain("new-branch");
  expect(details().getByText("new-branch")).toBeTruthy();
  expect(screen.queryByText("No snapshots yet")).toBeNull();
});
