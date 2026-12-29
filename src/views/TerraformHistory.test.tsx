import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { desktop } from "../desktop";
import type { Project, TerraformRun } from "../desktop";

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
    listTerraformRuns: vi.fn(),
    listTerraformModules: vi.fn(async () => ({ directories: [""], incomplete: false })),
    getTerraformTopology: vi.fn(),
    previewTerraform: vi.fn(),
    getTerraformTarget: vi.fn(),
    selectTerraformDirectory: vi.fn(),
  },
}));

const project: Project = {
  id: "first",
  name: "Project One",
  root_path: "C:\\projects\\one",
  trusted: true,
};
const prior: TerraformRun = {
  id: "prior",
  outcome: "no_changes",
  counts: { add: 0, change: 0, remove: 0, import: 0 },
  working_directory: "",
  started_at: "2026-11-27T12:00:00Z",
  finished_at: "2026-11-27T12:00:08Z",
};
const changes: TerraformRun = {
  ...prior,
  id: "recent",
  outcome: "changes",
  counts: { add: 3, change: 2, remove: 1, import: 0 },
  started_at: "2026-11-27T13:00:00Z",
  finished_at: "2026-11-27T13:00:03Z",
};

async function launch() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: 10_000 } } });
  render(<QueryClientProvider client={client}><App /></QueryClientProvider>);
  const user = userEvent.setup();
  await user.click(screen.getByRole("button", { name: "Terraform" }));
  return user;
}

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(desktop.listProjects).mockResolvedValue([project]);
  vi.mocked(desktop.listSnapshots).mockResolvedValue([]);
  vi.mocked(desktop.onSnapshotCaptured).mockResolvedValue(vi.fn());
  vi.mocked(desktop.listTerraformRuns).mockResolvedValue([]);
  vi.mocked(desktop.getTerraformTopology).mockResolvedValue({ nodes: [], dependencies: [], warnings: [] });
  vi.mocked(desktop.previewTerraform).mockResolvedValue(null);
  vi.mocked(desktop.listTerraformModules).mockResolvedValue({ directories: [""], incomplete: false });
  vi.mocked(desktop.getTerraformTarget).mockResolvedValue({ directory: "", selected: false, available: true });
});

async function previewButton() {
  const button = await screen.findByRole<HTMLButtonElement>("button", { name: "Preview changes" });
  await waitFor(() => expect(button.disabled).toBe(false));
  return button;
}

afterEach(cleanup);

describe("Terraform previews", () => {
  it("puts saved previews before the dependency graph", async () => {
    vi.mocked(desktop.listTerraformRuns).mockResolvedValue([changes, prior]);
    await launch();
    await screen.findByRole("heading", { name: "Preview history" });
    expect(screen.getAllByRole("heading", { level: 2 }).map((heading) => heading.textContent))
      .toEqual(["Preview directory", "Latest preview", "Preview history", "Configuration dependencies"]);
  });

  it("explains the empty state and purpose without offering infrastructure changes", async () => {
    await launch();
    expect(await screen.findByText("No saved previews yet.")).toBeTruthy();
    expect(screen.getByText(/Terraform may contact/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: /apply|destroy/i })).toBeNull();
  });

  it("guides users to register a folder when no projects are available", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([]);
    await launch();
    expect(await screen.findByRole("heading", { name: "Register a project folder" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Preview changes" })).toBeNull();
  });

  it("shows the latest counts and older records without allowing untrusted previews", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([{ ...project, trusted: false }]);
    vi.mocked(desktop.listTerraformRuns).mockResolvedValue([changes, prior]);
    const user = await launch();

    const latest = await screen.findByRole("region", { name: "Latest preview" });
    expect(await within(latest).findByText("Changes proposed")).toBeTruthy();
    expect(within(latest).getByText("3")).toBeTruthy();
    expect(within(latest).getByText("To remove")).toBeTruthy();
    expect(within(screen.getByRole("region", { name: "Preview history" })).getByText("No changes")).toBeTruthy();
    const button = screen.getByRole<HTMLButtonElement>("button", { name: "Preview changes" });
    await user.click(button);
    expect(button.disabled).toBe(true);
    expect(desktop.previewTerraform).not.toHaveBeenCalled();
  });

  it("runs once, shows waiting state, then replaces stale history with the saved result", async () => {
    let finish: (run: TerraformRun) => void = () => undefined;
    vi.mocked(desktop.previewTerraform).mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    let finishStale: (runs: TerraformRun[]) => void = () => undefined;
    vi.mocked(desktop.listTerraformRuns)
      .mockReturnValueOnce(new Promise((resolve) => { finishStale = resolve; }))
      .mockResolvedValue([changes, prior]);
    const user = await launch();
    await user.click(await previewButton());
    const pending = await screen.findByRole<HTMLButtonElement>("button", { name: "Preview in progress…" });
    expect(pending.disabled).toBe(true);
    await user.click(pending);
    expect(desktop.previewTerraform).toHaveBeenCalledTimes(1);
    expect(desktop.previewTerraform).toHaveBeenCalledWith(project.id, "");
    await act(async () => finish(changes));
    const latest = screen.getByRole("region", { name: "Latest preview" });
    expect(await within(latest).findByText("Changes proposed")).toBeTruthy();
    await act(async () => finishStale([]));
    expect(within(latest).getByText("Changes proposed")).toBeTruthy();
  });

  it("distinguishes declining confirmation from a failed preview", async () => {
    const user = await launch();
    await screen.findByText("No saved previews yet.");
    await user.click(await previewButton());
    expect(await screen.findByText("Preview canceled. No Terraform command ran.")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(desktop.listTerraformRuns).toHaveBeenCalledTimes(1);
  });

  it("shows a saved unsupported backend result without losing prior history", async () => {
    const unsupported: TerraformRun = { ...changes, outcome: "unsupported_backend", counts: null };
    vi.mocked(desktop.listTerraformRuns).mockResolvedValueOnce([prior]).mockResolvedValue([unsupported, prior]);
    vi.mocked(desktop.previewTerraform).mockResolvedValue(unsupported);
    const user = await launch();
    const latest = screen.getByRole("region", { name: "Latest preview" });
    await within(latest).findByText("No changes");
    await user.click(await previewButton());
    expect(await within(latest).findByText("Unsupported backend")).toBeTruthy();
    expect(within(latest).getByText(/Run this preview from your terminal/)).toBeTruthy();
    expect(within(latest).queryByText("To add")).toBeNull();
    expect(within(screen.getByRole("region", { name: "Preview history" })).getByText("No changes")).toBeTruthy();
  });

  it("leaves saved history visible on an IPC error", async () => {
    vi.mocked(desktop.listTerraformRuns).mockResolvedValue([prior]);
    vi.mocked(desktop.previewTerraform).mockRejectedValue(new Error("Devpulse could not access its local database."));
    const user = await launch();
    await user.click(await previewButton());
    expect((await screen.findByRole("alert")).textContent).toContain("local database");
    expect(within(screen.getByRole("region", { name: "Latest preview" })).getByText("No changes")).toBeTruthy();
  });

  it("keeps an in-flight preview scoped to its original project", async () => {
    const other = { ...project, id: "second", name: "Project Two" };
    vi.mocked(desktop.listProjects).mockResolvedValue([project, other]);
    vi.mocked(desktop.listTerraformRuns).mockImplementation(async (id) => id === project.id ? [changes] : [prior]);
    let finish: (run: TerraformRun) => void = () => undefined;
    vi.mocked(desktop.previewTerraform).mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    const user = await launch();
    await user.click(await previewButton());
    await user.click(screen.getByRole("button", { name: other.name }));
    const latest = screen.getByRole("region", { name: "Latest preview" });
    expect(await within(latest).findByText("No changes")).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Preview in progress…" }).disabled).toBe(true);
    await act(async () => finish(changes));
    await waitFor(() => expect(screen.getByRole<HTMLButtonElement>("button", { name: "Preview changes" }).disabled).toBe(false));
    expect(within(latest).getByText("No changes")).toBeTruthy();
    expect(vi.mocked(desktop.listTerraformRuns).mock.calls.filter(([id]) => id === other.id)).toHaveLength(1);
  });

  it("keeps the backend warning one click away instead of printing it above the content", async () => {
    await launch();
    await screen.findByText("No saved previews yet.");
    const summary = screen.getByText("How previews work");
    const details = summary.closest("details")!;
    expect(details.open).toBe(false);
    expect(within(details).getByText(/Terraform may contact/)).toBeTruthy();
    expect(within(details).getByText(/HCP Terraform remote runs are not supported/)).toBeTruthy();
  });

  it("shows how long the latest preview took", async () => {
    vi.mocked(desktop.listTerraformRuns).mockResolvedValue([changes, prior]);
    await launch();
    const latest = await screen.findByRole("region", { name: "Latest preview" });
    expect(await within(latest).findByText("Took 3 s")).toBeTruthy();
  });

  it("lists what to check after a failed preview, and only then", async () => {
    const failed: TerraformRun = { ...changes, id: "failed", outcome: "failed", counts: null };
    vi.mocked(desktop.listTerraformRuns).mockResolvedValue([failed, prior]);
    await launch();
    const latest = await screen.findByRole("region", { name: "Latest preview" });
    expect(await within(latest).findByText("Preview failed")).toBeTruthy();
    expect(within(latest).getByText("Folder is initialized")).toBeTruthy();
    expect(within(latest).getByText("Required variables are set")).toBeTruthy();
    expect(within(latest).getByText("Credentials and backend are reachable")).toBeTruthy();
    expect(within(latest).queryByText("To add")).toBeNull();
  });

  it("does not show the checklist for a successful preview", async () => {
    vi.mocked(desktop.listTerraformRuns).mockResolvedValue([changes, prior]);
    await launch();
    const latest = await screen.findByRole("region", { name: "Latest preview" });
    await within(latest).findByText("Changes proposed");
    expect(within(latest).queryByText("Folder is initialized")).toBeNull();
  });

  it("marks each earlier preview with a tone and calls out consecutive failures", async () => {
    const failed = (id: string, finished: string): TerraformRun => ({
      ...changes, id, outcome: "failed", counts: null, finished_at: finished,
    });
    vi.mocked(desktop.listTerraformRuns).mockResolvedValue([
      failed("f1", "2026-11-27T13:00:03Z"), failed("f2", "2026-11-27T12:30:03Z"),
      failed("f3", "2026-11-27T12:10:03Z"), prior,
    ]);
    await launch();
    const history = await screen.findByRole("region", { name: "Preview history" });
    expect(within(history).getByText("3 failed in a row in Project root")).toBeTruthy();
    const tones = within(history).getAllByRole("listitem").map((item) => item.getAttribute("data-tone"));
    expect(tones).toEqual(["bad", "bad", "idle"]);
  });

  it("stays quiet about failures when the last preview did not fail repeatedly", async () => {
    const failed: TerraformRun = { ...changes, id: "f", outcome: "failed", counts: null };
    vi.mocked(desktop.listTerraformRuns).mockResolvedValue([failed, prior, changes]);
    await launch();
    const history = await screen.findByRole("region", { name: "Preview history" });
    expect(within(history).queryByText(/failed in a row/)).toBeNull();
  });
});

describe("Preview working directory", () => {
  const nested = { directories: ["live/shared", "live/staging", "modules/network"], incomplete: false };
  const picker = () => screen.findByRole<HTMLSelectElement>("combobox", { name: "Working directory" });
  const button = () => screen.getByRole<HTMLButtonElement>("button", { name: "Preview changes" });

  it("requires a choice for nested configuration and never picks the first module", async () => {
    vi.mocked(desktop.listTerraformModules).mockResolvedValue(nested);
    vi.mocked(desktop.getTerraformTarget).mockResolvedValue({ directory: null, selected: false, available: false });
    vi.mocked(desktop.selectTerraformDirectory)
      .mockResolvedValue({ directory: "live/staging", selected: true, available: true });
    const user = await launch();

    const select = await picker();
    expect(select.selectedOptions[0].textContent).toBe("Choose a directory");
    expect(button().disabled).toBe(true);
    await user.selectOptions(select, "live/staging");
    expect(desktop.selectTerraformDirectory).toHaveBeenCalledWith(project.id, "live/staging");
    await user.click(await previewButton());
    expect(desktop.previewTerraform).toHaveBeenCalledWith(project.id, "live/staging");
  });

  it("keeps browsing modules separate from the preview directory", async () => {
    vi.mocked(desktop.listTerraformModules).mockResolvedValue(nested);
    vi.mocked(desktop.getTerraformTarget)
      .mockResolvedValue({ directory: "live/shared", selected: true, available: true });
    const user = await launch();

    const select = await picker();
    await user.selectOptions(await screen.findByRole("combobox", { name: "Module directory" }), "modules/network");
    expect(select.selectedOptions[0].textContent).toBe("live/shared");
    expect(desktop.selectTerraformDirectory).not.toHaveBeenCalled();
    await user.click(await previewButton());
    expect(desktop.previewTerraform).toHaveBeenCalledWith(project.id, "live/shared");
  });

  it("blocks previews when the selected directory is gone instead of falling back", async () => {
    vi.mocked(desktop.listTerraformModules).mockResolvedValue({ directories: ["", "live/shared"], incomplete: false });
    vi.mocked(desktop.getTerraformTarget)
      .mockResolvedValue({ directory: "live/gone", selected: true, available: false });
    await launch();

    const select = await picker();
    expect(select.selectedOptions[0].textContent).toBe("live/gone (unavailable)");
    expect(screen.getByText(/live\/gone is missing, no longer holds Terraform configuration, or has a path too long/)).toBeTruthy();
    expect(button().disabled).toBe(true);
  });

  it("keeps a valid selection usable when an incomplete scan did not list it", async () => {
    vi.mocked(desktop.listTerraformModules).mockResolvedValue({ directories: ["live/shared"], incomplete: true });
    vi.mocked(desktop.getTerraformTarget)
      .mockResolvedValue({ directory: "live/deep", selected: true, available: true });
    await launch();
    expect((await picker()).selectedOptions[0].textContent).toBe("live/deep");
    await previewButton();
  });

  it("checks the directory again after the backend rejects a preview", async () => {
    vi.mocked(desktop.listTerraformModules).mockResolvedValue(nested);
    vi.mocked(desktop.getTerraformTarget)
      .mockResolvedValueOnce({ directory: "live/shared", selected: true, available: true })
      .mockResolvedValue({ directory: "live/shared", selected: true, available: false });
    vi.mocked(desktop.previewTerraform).mockRejectedValue(new Error("Choose another directory."));
    const user = await launch();
    await user.click(await previewButton());
    expect(await screen.findByText("Choose another directory.")).toBeTruthy();
    await waitFor(() => expect(button().disabled).toBe(true));
  });

  it("does not read or offer directories for an untrusted folder", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([{ ...project, trusted: false }]);
    await launch();
    await screen.findByText("No saved previews yet.");
    expect(screen.queryByRole("combobox", { name: "Working directory" })).toBeNull();
    expect(desktop.getTerraformTarget).not.toHaveBeenCalled();
    expect(desktop.listTerraformModules).not.toHaveBeenCalled();
  });

  it("labels every run with its directory and counts failures per directory", async () => {
    const failed = (id: string, working_directory: string | null): TerraformRun =>
      ({ ...changes, id, outcome: "failed", counts: null, working_directory });
    vi.mocked(desktop.listTerraformRuns).mockResolvedValue([
      failed("a", "live/staging"), failed("b", "live/shared"), failed("c", "live/staging"), failed("d", null), prior,
    ]);
    await launch();
    const latest = await screen.findByRole("region", { name: "Latest preview" });
    expect(await within(latest).findByText("live/staging")).toBeTruthy();
    const history = screen.getByRole("region", { name: "Preview history" });
    expect(within(history).getAllByRole("listitem").map((item) => item.querySelector("code")?.textContent))
      .toEqual(["live/shared", "live/staging", "Project root (saved before directories could be chosen)", "Project root"]);
    expect(within(history).getByText("2 failed in a row in live/staging")).toBeTruthy();
  });
});
