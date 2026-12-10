import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "./App";
import { desktop } from "./desktop";

vi.mock("./desktop", () => ({
  desktop: {
    getStartupState: async () => ({ available: false, enabled: false }),
    listProjects: vi.fn(),
    registerProject: vi.fn(),
    relocateProject: vi.fn(),
    setProjectTrust: vi.fn(),
    captureSnapshot: vi.fn(),
    listSnapshots: vi.fn(),
    compareSnapshots: vi.fn(),
    inspectEnvironment: vi.fn(),
    listDeployments: vi.fn(),
    getProjectActivity: vi.fn(),
    getActionsRunDetail: vi.fn(),
    getProjectNote: vi.fn().mockResolvedValue(null),
    listToolchain: vi.fn(),
    refreshAll: vi.fn(),
    onSnapshotCaptured: vi.fn(),
  },
}));

const project = {
  id: "project",
  name: "example-repo",
  root_path: "C:\\projects\\example-repo",
  trusted: false,
};
const git = {
  branch: "main",
  upstream: "origin/main",
  head: "123456789",
  divergence_known: true,
  ahead: 1,
  behind: 2,
  staged: 1,
  unstaged: 2,
  untracked: 3,
  conflicted: 0,
};
const older = {
  id: "old",
  project_id: project.id,
  captured_at: "2026-11-24T10:00:00Z",
  git: { ...git, branch: "dev" },
};
const run = { run_id: "91234567890123456", attempt: 2, workflow_name: "Ship staging", pr_number: null };
const latest = {
  id: "new",
  project_id: project.id,
  captured_at: "2026-11-25T10:00:00Z",
  git,
};

function launch() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <App />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(desktop.listProjects).mockResolvedValue([]);
  vi.mocked(desktop.listSnapshots).mockResolvedValue([]);
  vi.mocked(desktop.listDeployments).mockResolvedValue([]);
  vi.mocked(desktop.getProjectNote).mockResolvedValue(null);
  vi.mocked(desktop.getProjectActivity).mockResolvedValue({
    status: { kind: "idle" }, checked_at: "2026-11-28T14:00:00Z",
  });
  vi.mocked(desktop.inspectEnvironment).mockResolvedValue({
    files: [],
    os_names: [],
  });
  vi.mocked(desktop.listToolchain).mockResolvedValue([]);
  vi.mocked(desktop.onSnapshotCaptured).mockResolvedValue(vi.fn());
});

afterEach(cleanup);

describe("project workbench", () => {
  it("keeps the current folder when the change picker is canceled", async () => {
    const trusted = { ...project, trusted: true };
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted]);
    vi.mocked(desktop.relocateProject).mockResolvedValue(null);
    launch();

    await userEvent.setup().click(await screen.findByRole("button", { name: "Change folder" }));
    await waitFor(() => expect((screen.getByRole("button", { name: "Change folder" }) as HTMLButtonElement).disabled).toBe(false));
    expect(screen.getByText(trusted.root_path)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Revoke trust" })).toBeTruthy();
  });

  it("sets the new folder as untrusted and retains saved snapshots without old live activity", async () => {
    const trusted = { ...project, trusted: true };
    const moved = { ...project, root_path: "D:\\relocated\\example-repo" };
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted]);
    vi.mocked(desktop.relocateProject).mockResolvedValue(moved);
    vi.mocked(desktop.listSnapshots).mockResolvedValue([latest]);
    vi.mocked(desktop.getProjectActivity).mockResolvedValue({
      status: { kind: "deploying", run, target: "Staging", step: "Publish image" },
      checked_at: "2026-11-28T14:00:00Z",
    });
    launch();

    expect(await screen.findByRole("button", { name: /Deploying.*Staging/i })).toBeTruthy();
    await userEvent.setup().click(screen.getByRole("button", { name: "Change folder" }));
    expect(await screen.findByText(moved.root_path)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Trust folder" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Deploying.*Staging/i })).toBeNull();
    expect(screen.getByText("origin/main")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Capture snapshot" })).toBeNull();
  });

  it("opens the precise run independently of the history day and drops the selection on project change", async () => {
    const other = { ...project, id: "other", name: "other-project", trusted: true };
    vi.mocked(desktop.listProjects).mockResolvedValue([{ ...project, trusted: true }, other]);
    vi.mocked(desktop.getProjectActivity).mockResolvedValue({
      status: { kind: "deploying", run, target: "Staging", step: "Publish image" },
      checked_at: "2026-11-28T14:00:00Z",
    });
    let completeRun!: () => void;
    vi.mocked(desktop.getActionsRunDetail).mockImplementation(() => new Promise((resolve) => {
      completeRun = () => resolve({ run, jobs: [] });
    }));

    launch();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: /Deploying.*Staging.*Publish image/i }));
    const heading = await screen.findByRole("heading", { name: "GitHub Actions run" });
    expect(document.activeElement).toBe(heading);
    expect(desktop.getActionsRunDetail).toHaveBeenCalledWith(project.id, run.run_id, 2);
    await user.click(screen.getByRole("button", { name: "Previous day" }));
    expect(screen.getByRole("heading", { name: "GitHub Actions run" })).toBeTruthy();
    expect(desktop.getActionsRunDetail).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: other.name }));
    completeRun();
    expect(screen.queryByRole("heading", { name: "GitHub Actions run" })).toBeNull();
    expect(desktop.getActionsRunDetail).not.toHaveBeenCalledWith(other.id, run.run_id, 2);
  });

  it("shows a copyable Windows path and keeps capture disabled if native trust is declined", async () => {
    const nativePath = String.raw`\\?\C:\projects\example-repo`;
    const selected = { ...project, root_path: nativePath };
    vi.mocked(desktop.listProjects).mockResolvedValue([selected]);
    vi.mocked(desktop.setProjectTrust).mockResolvedValue(selected);
    launch();
    expect(await screen.findByText(project.root_path)).toBeTruthy();
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "Trust folder" }));
    expect(desktop.setProjectTrust).toHaveBeenCalledWith(project.id, true);
    expect(await screen.findByRole("button", { name: "Trust folder" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Capture snapshot" })).toBeNull();
  });

  it("registers without capturing, then enables capture only after trust is granted", async () => {
    let projects: (typeof project)[] = [];
    vi.mocked(desktop.listProjects).mockImplementation(async () => projects);
    vi.mocked(desktop.registerProject).mockImplementation(async () => {
      projects = [project];
      return project;
    });
    vi.mocked(desktop.setProjectTrust).mockImplementation(async (_id, trusted) => {
      projects = [{ ...project, trusted }];
      return projects[0];
    });
    vi.mocked(desktop.captureSnapshot).mockImplementation(async () => {
      vi.mocked(desktop.listSnapshots).mockResolvedValue([latest]);
      return latest;
    });
    launch();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Choose project folder" }));
    expect(await screen.findByRole("heading", { name: project.name })).toBeTruthy();
    expect(desktop.captureSnapshot).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Capture snapshot" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Trust folder" }));
    await user.click(await screen.findByRole("button", { name: "Capture snapshot" }));
    expect(desktop.captureSnapshot).toHaveBeenCalledWith(project.id);
    expect(await screen.findByText("origin/main")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Revoke trust" }));
    await screen.findByRole("button", { name: "Trust folder" });
    expect(screen.queryByRole("button", { name: "Capture snapshot" })).toBeNull();
    expect(screen.getByText("origin/main")).toBeTruthy();
  });

  it("selects previous captures and refreshes history on a desktop snapshot event", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([{ ...project, trusted: true }]);
    vi.mocked(desktop.listSnapshots).mockResolvedValue([latest, older]);
    launch();
    const user = userEvent.setup();
    const select = await screen.findByRole("combobox", { name: "Snapshot history" });
    await user.selectOptions(select, older.id);
    const report = screen.getByRole("region", { name: "Git snapshot" });
    expect(within(report).getByText("dev")).toBeTruthy();
    const listener = vi.mocked(desktop.onSnapshotCaptured).mock.calls[0][0];
    listener(project.id);
    await waitFor(() => expect(desktop.listSnapshots).toHaveBeenCalledTimes(2));
    expect(within(report).getByText("dev")).toBeTruthy();
  });

  it("shows only masked environment key metadata and separates toolchain state", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([project]);
    vi.mocked(desktop.inspectEnvironment).mockResolvedValue({
      files: [{ name: ".env.local", entries: [{ name: "DATABASE_URL", has_value: true }] }],
      os_names: ["PATH"],
    });
    vi.mocked(desktop.listToolchain).mockResolvedValue([
      { name: "git", path: "C:\\Program Files\\Git\\cmd\\git.exe", version: "2.54.0", version_state: "available", auth_state: "not_checked" },
    ]);
    launch();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Environment" }));
    expect(await screen.findByText("DATABASE_URL")).toBeTruthy();
    expect(screen.getByText("Set")).toBeTruthy();
    expect(screen.getByText("PATH")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Toolchain" }));
    expect(await screen.findByText("2.54.0")).toBeTruthy();
    expect(screen.getByText("Not checked")).toBeTruthy();
  });

  it("compares a capture with the previous stored snapshot on request", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([{ ...project, trusted: true }]);
    vi.mocked(desktop.listSnapshots).mockResolvedValue([latest, older]);
    vi.mocked(desktop.compareSnapshots).mockResolvedValue({
      branch_changed: true, head_changed: false, upstream_changed: false, divergence_known: true,
      ahead: 0, behind: 1, staged: 0, unstaged: 0, untracked: 0, conflicted: 0,
    });
    launch();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Compare with previous" }));
    expect(await screen.findByText("Branch changed")).toBeTruthy();
    expect(desktop.compareSnapshots).toHaveBeenCalledWith(project.id, older.id, latest.id);
  });

  it("distinguishes unavailable upstream divergence from an observed zero", async () => {
    const noDivergence = { ...latest, git: { ...git, ahead: 0, behind: 0, divergence_known: false } };
    const comparison = {
      branch_changed: false, head_changed: false, upstream_changed: false, divergence_known: false,
      ahead: 0, behind: 0, staged: 0, unstaged: 0, untracked: 0, conflicted: 0,
    };
    vi.mocked(desktop.listProjects).mockResolvedValue([{ ...project, trusted: true }]);
    vi.mocked(desktop.listSnapshots).mockResolvedValue([noDivergence, older]);
    vi.mocked(desktop.compareSnapshots).mockResolvedValue(comparison);

    launch();
    expect(await screen.findByText("origin/main")).toBeTruthy();
    expect(screen.getAllByText("Unavailable")).toHaveLength(2);
    await userEvent.setup().click(screen.getByRole("button", { name: "Compare with previous" }));
    expect(await screen.findByText("Ahead and behind counts cannot be compared.")).toBeTruthy();
  });
});
