import { focusManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "./App";
import { desktop } from "./desktop";

vi.mock("./desktop", () => ({
  desktop: {
    getStartupState: async () => ({ available: false, enabled: false }),
    getCodexConnection: vi.fn(),
    connectCodex: vi.fn(),
    disconnectCodex: vi.fn(),
    listProjects: vi.fn(),
    registerProject: vi.fn(),
    relocateProject: vi.fn(),
    setProjectTrust: vi.fn(),
    getProjectAgentSharing: vi.fn(),
    setProjectAgentSharing: vi.fn(),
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
    onSessionsChanged: async () => () => undefined,
    onPlanningChanged: async () => () => undefined,
    getProjectPlan: async () => ({ tasks: [], milestones: [] }),
    onSnapshotCaptured: vi.fn(),
    getTerraformCheck: vi.fn(),
    onTerraformCheckChanged: vi.fn(),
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

function launch(staleTime?: number) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime } } });
  return render(
    <QueryClientProvider client={client}>
      <App />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(desktop.listProjects).mockResolvedValue([]);
  vi.mocked(desktop.getProjectAgentSharing).mockResolvedValue(false);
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
  vi.mocked(desktop.getCodexConnection).mockResolvedValue("not_connected");
  vi.mocked(desktop.onSnapshotCaptured).mockResolvedValue(vi.fn());
  vi.mocked(desktop.getTerraformCheck).mockResolvedValue(null);
  vi.mocked(desktop.onTerraformCheckChanged).mockResolvedValue(vi.fn());
});

afterEach(cleanup);

describe("Settings", () => {
  it("opens from the sidebar, drops the project tabs and returns to Overview when a project is picked", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([project]);
    launch();
    const user = userEvent.setup();
    expect(await screen.findByRole("navigation", { name: "Workspace sections" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Toolchain" })).toBeNull();

    await user.click(screen.getByRole("button", { name: "Settings" }));
    expect(await screen.findByRole("heading", { name: "Settings", level: 1 })).toBeTruthy();
    expect(screen.queryByRole("navigation", { name: "Workspace sections" })).toBeNull();
    expect(screen.getByRole("button", { name: "Settings" }).getAttribute("aria-current")).toBe("page");

    await user.click(screen.getByRole("button", { name: "example-repo" }));
    expect(await screen.findByRole("navigation", { name: "Workspace sections" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Settings", level: 1 })).toBeNull();
  });

  it("gathers the app-wide options: Codex, Windows startup, global environment and toolchain", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([project]);
    launch();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Settings" }));

    expect(await screen.findByRole("heading", { name: "Windows startup" })).toBeTruthy();
    expect(screen.getByRole("checkbox", { name: "Start with Windows" })).toBeTruthy();
    await user.click(screen.getByRole("tab", { name: "Agents" }));
    expect(await screen.findByRole("heading", { name: "Codex connection" })).toBeTruthy();
    expect(await screen.findByText("Not connected")).toBeTruthy();
    await user.click(screen.getByRole("tab", { name: "Toolchain" }));
    expect(await screen.findByRole("heading", { name: "CLI inventory" })).toBeTruthy();
    await user.click(screen.getByRole("tab", { name: "Environment" }));
    expect(await screen.findByRole("heading", { name: "Global environment" })).toBeTruthy();
  });

  it("works before any project is registered", async () => {
    launch();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Settings" }));
    await user.click(await screen.findByRole("tab", { name: "Environment" }));
    expect(await screen.findByText("Register a project folder to list the environment names.")).toBeTruthy();
    expect(desktop.inspectEnvironment).not.toHaveBeenCalled();
  });
});

describe("Agent sharing in Overview", () => {
  const trusted = { ...project, trusted: true };
  const sharing = () => screen.getByRole<HTMLInputElement>("checkbox", { name: "Share status with agents" });
  const ready = () => waitFor(() => expect(sharing().disabled).toBe(false), { timeout: 3_000 });

  it("starts off and only changes after an explicit action is confirmed", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted]);
    let confirmShare!: (shared: boolean) => void;
    vi.mocked(desktop.setProjectAgentSharing).mockImplementationOnce(() => new Promise((resolve) => {
      confirmShare = resolve;
    })).mockResolvedValueOnce(false);
    launch();

    const user = userEvent.setup();
    await ready();
    expect(sharing().checked).toBe(false);
    expect(desktop.setProjectAgentSharing).not.toHaveBeenCalled();
    await user.click(sharing());
    expect(desktop.setProjectAgentSharing).toHaveBeenCalledWith(project.id, true);
    expect(sharing().checked).toBe(false);
    await act(async () => confirmShare(true));
    await waitFor(() => expect(sharing().checked).toBe(true));
    await ready();
    await user.click(sharing());
    expect(desktop.setProjectAgentSharing).toHaveBeenCalledWith(project.id, false);
    await waitFor(() => expect(sharing().checked).toBe(false));
  });

  it("does not read or enable sharing for an untrusted folder", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([project]);
    launch();

    const control = await screen.findByRole<HTMLInputElement>("checkbox", { name: "Share status with agents" });
    expect(control.disabled).toBe(true);
    expect(control.checked).toBe(false);
    expect(desktop.getProjectAgentSharing).not.toHaveBeenCalled();
  });

  it.each([true, false])("preserves the prior setting (%s) when saving fails", async (previous) => {
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted]);
    vi.mocked(desktop.getProjectAgentSharing).mockResolvedValue(previous);
    vi.mocked(desktop.setProjectAgentSharing).mockRejectedValue(new Error("Unable to update sharing."));
    launch();

    await ready();
    expect(sharing().checked).toBe(previous);
    await userEvent.setup().click(sharing());
    expect((await screen.findByRole("alert")).textContent).toContain("Unable to update sharing.");
    expect(sharing().checked).toBe(previous);
    expect(sharing().disabled).toBe(false);
  });

  it("does not restore sharing when the original folder is trusted again", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted]);
    vi.mocked(desktop.setProjectTrust).mockResolvedValueOnce(project).mockResolvedValueOnce(trusted);
    vi.mocked(desktop.getProjectAgentSharing).mockResolvedValueOnce(true);
    launch(Infinity);

    const user = userEvent.setup();
    await waitFor(() => expect(sharing().checked).toBe(true));
    await user.click(screen.getByRole("button", { name: "Revoke trust" }));
    await screen.findByRole("button", { name: "Trust folder" });
    expect(sharing().disabled).toBe(true);
    expect(sharing().checked).toBe(false);
    await user.click(screen.getByRole("button", { name: "Trust folder" }));
    await ready();
    expect(sharing().checked).toBe(false);
    expect(desktop.setProjectAgentSharing).not.toHaveBeenCalled();
  });

  it("discards consent for a relocated folder even if the project moves back", async () => {
    const moved = { ...project, root_path: "D:\\relocated\\example-repo" };
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted]);
    vi.mocked(desktop.relocateProject).mockResolvedValueOnce(moved).mockResolvedValueOnce(project);
    vi.mocked(desktop.setProjectTrust).mockResolvedValueOnce(trusted);
    vi.mocked(desktop.getProjectAgentSharing).mockResolvedValueOnce(true);
    launch(Infinity);

    const user = userEvent.setup();
    await waitFor(() => expect(sharing().checked).toBe(true));
    await user.click(screen.getByRole("button", { name: "Change folder" }));
    expect(await screen.findByText(moved.root_path)).toBeTruthy();
    expect(sharing().disabled).toBe(true);
    expect(sharing().checked).toBe(false);
    await user.click(screen.getByRole("button", { name: "Change folder" }));
    expect(await screen.findByText(project.root_path)).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Trust folder" }));
    await ready();
    expect(sharing().checked).toBe(false);
    expect(desktop.setProjectAgentSharing).not.toHaveBeenCalled();
  });
});

describe("Terraform check in Overview", () => {
  const checkedAt = "2026-12-14T11:30:00Z";
  const trusted = { ...project, trusted: true };
  const section = () => screen.findByRole("region", { name: "Terraform check" });

  it("does not read a saved result for an untrusted folder", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([project]);
    launch();

    expect(within(await section()).getByText("Trust this folder to enable background checks.")).toBeTruthy();
    expect(desktop.getTerraformCheck).not.toHaveBeenCalled();
  });

  it("waits for the event listener before reading the first result", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted]);
    let finishSubscription!: (unlisten: () => void) => void;
    vi.mocked(desktop.onTerraformCheckChanged).mockImplementation(() => new Promise((resolve) => {
      finishSubscription = resolve;
    }));
    launch();

    const panel = within(await section());
    expect(panel.getByText("Waiting for the first check.")).toBeTruthy();
    expect(desktop.getTerraformCheck).not.toHaveBeenCalled();
    await act(async () => finishSubscription(vi.fn()));
    await waitFor(() => expect(desktop.getTerraformCheck).toHaveBeenCalledWith(project.id));
    expect(panel.getByText("Waiting for the first check.")).toBeTruthy();
  });

  it.each([
    ["configuration_read", "Configuration read"],
    ["warnings", "Configuration warnings"],
    ["no_root_configuration", "No root configuration"],
    ["unavailable", "Check unavailable"],
  ] as const)("shows %s with its check time", async (status, label) => {
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted]);
    vi.mocked(desktop.getTerraformCheck).mockResolvedValue({ status, checked_at: checkedAt });
    launch();

    const panel = await section();
    expect(await within(panel).findByText(label)).toBeTruthy();
    expect(panel.querySelector("time")?.getAttribute("datetime")).toBe(checkedAt);
  });

  it("replaces an in-flight read only when the active project publishes a check", async () => {
    const other = { ...trusted, id: "other", name: "other-project" };
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted, other]);
    let finishStaleRead!: () => void;
    vi.mocked(desktop.getTerraformCheck).mockImplementationOnce(() => new Promise((resolve) => {
      finishStaleRead = () => resolve(null);
    }));
    vi.mocked(desktop.getTerraformCheck).mockResolvedValueOnce({ status: "warnings", checked_at: checkedAt });
    launch();

    const panel = within(await section());
    await waitFor(() => expect(desktop.getTerraformCheck).toHaveBeenCalledTimes(1));
    const notify = vi.mocked(desktop.onTerraformCheckChanged).mock.calls[0][0];
    await act(async () => notify(other.id));
    expect(desktop.getTerraformCheck).toHaveBeenCalledTimes(1);
    await act(async () => notify(project.id));
    expect(await panel.findByText("Configuration warnings")).toBeTruthy();
    await act(async () => finishStaleRead());
    expect(panel.getByText("Configuration warnings")).toBeTruthy();
  });

  it("does not reuse a previous result when trust is granted again", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted]);
    vi.mocked(desktop.setProjectTrust).mockResolvedValueOnce(project).mockResolvedValueOnce(trusted);
    vi.mocked(desktop.getTerraformCheck).mockResolvedValueOnce({ status: "warnings", checked_at: checkedAt });
    launch();

    const user = userEvent.setup();
    const panel = within(await section());
    expect(await panel.findByText("Configuration warnings")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Revoke trust" }));
    expect(await panel.findByText("Trust this folder to enable background checks.")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Trust folder" }));
    expect(await panel.findByText("Waiting for the first check.")).toBeTruthy();
    expect(panel.queryByText("Configuration warnings")).toBeNull();
    await waitFor(() => expect(desktop.getTerraformCheck).toHaveBeenCalledTimes(2));
  });

  it("discards a folder's result even if the project is moved back to it", async () => {
    const moved = { ...project, root_path: "D:\\relocated\\example-repo" };
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted]);
    vi.mocked(desktop.relocateProject).mockResolvedValueOnce(moved).mockResolvedValueOnce(project);
    vi.mocked(desktop.setProjectTrust).mockResolvedValueOnce(trusted);
    vi.mocked(desktop.getTerraformCheck).mockResolvedValueOnce({ status: "warnings", checked_at: checkedAt });
    let finishSubscription!: (unlisten: () => void) => void;
    vi.mocked(desktop.onTerraformCheckChanged).mockResolvedValueOnce(vi.fn()).mockImplementationOnce(
      () => new Promise((resolve) => { finishSubscription = resolve; }),
    );
    launch();

    const user = userEvent.setup();
    const panel = within(await section());
    expect(await panel.findByText("Configuration warnings")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Change folder" }));
    expect(await screen.findByText(moved.root_path)).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Change folder" }));
    expect(await screen.findByText(project.root_path)).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Trust folder" }));
    expect(await panel.findByText("Waiting for the first check.")).toBeTruthy();
    expect(panel.queryByText("Configuration warnings")).toBeNull();
    await act(async () => finishSubscription(vi.fn()));
  });

  it("refreshes on return to Overview after an update while away", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted]);
    vi.mocked(desktop.getTerraformCheck)
      .mockResolvedValueOnce({ status: "configuration_read", checked_at: checkedAt })
      .mockResolvedValueOnce({ status: "warnings", checked_at: checkedAt });
    launch(10_000);

    const user = userEvent.setup();
    expect(await within(await section()).findByText("Configuration read")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Settings" }));
    expect(screen.queryByRole("region", { name: "Terraform check" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "example-repo" }));
    expect(await within(await section()).findByText("Configuration warnings")).toBeTruthy();
  });

  it("reads the latest saved result when the window regains focus", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([trusted]);
    vi.mocked(desktop.getTerraformCheck)
      .mockResolvedValueOnce({ status: "configuration_read", checked_at: checkedAt })
      .mockResolvedValueOnce({ status: "warnings", checked_at: checkedAt });
    launch(10_000);

    const panel = within(await section());
    expect(await panel.findByText("Configuration read")).toBeTruthy();
    try {
      await act(async () => focusManager.setFocused(false));
      await act(async () => focusManager.setFocused(true));
      expect(await panel.findByText("Configuration warnings")).toBeTruthy();
    } finally {
      focusManager.setFocused(undefined);
    }
  });
});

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

  it("switches the snapshot panel when a history bar is clicked", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([{ ...project, trusted: true }]);
    vi.mocked(desktop.listSnapshots).mockResolvedValue([latest, older]);
    launch();
    const user = userEvent.setup();
    const report = await screen.findByRole("region", { name: "Git snapshot" });
    const track = await within(report).findByRole("group", { name: "Snapshot history, oldest to newest" });
    expect(within(report).queryByText("Not the latest")).toBeNull();
    const bars = within(track).getAllByRole("button");
    expect(bars).toHaveLength(2);
    await user.click(bars[0]);
    expect(within(report).getByText("Not the latest")).toBeTruthy();
    expect(bars[0].getAttribute("aria-pressed")).toBe("true");
    expect((within(report).getByRole("combobox", { name: "Snapshot history" }) as HTMLSelectElement).value).toBe(older.id);
    await user.click(bars[1]);
    expect(within(report).queryByText("Not the latest")).toBeNull();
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
    expect(within(screen.getByRole("region", { name: "Project .env files" })).getByText("Set")).toBeTruthy();
    expect(screen.queryByText("PATH")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Settings" }));
    await user.click(await screen.findByRole("tab", { name: "Environment" }));
    expect(await screen.findByText("PATH")).toBeTruthy();
    await user.click(screen.getByRole("tab", { name: "Toolchain" }));
    expect(await screen.findByText("v2.54.0")).toBeTruthy();
    expect(screen.getByText("Auth: Not checked")).toBeTruthy();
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
