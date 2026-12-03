import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { desktop } from "../desktop";

vi.mock("../desktop", () => ({
  desktop: {
    listProjects: vi.fn(),
    listSnapshots: vi.fn(),
    listDeployments: vi.fn(),
    refreshDeployments: vi.fn(),
    onSnapshotCaptured: vi.fn(),
  },
}));

const project = {
  id: "project",
  name: "workbench",
  root_path: "C:\\projects\\workbench",
  trusted: true,
};

const workflow = {
  provider: "gh" as const,
  external_id: "workflow:123",
  title: "Build cargo package",
  state: "success",
  occurred_at: "2026-11-28T14:00:00Z",
  environment: null,
  revision: "abcdef012345",
  url: "https://github.com/example/workbench/actions/runs/123",
};

const preview = {
  ...workflow,
  provider: "vercel" as const,
  external_id: "preview:45",
  title: "Preview deployment",
  state: "failed",
  occurred_at: "2026-11-28T13:00:00Z",
  environment: "preview",
  revision: null,
  url: null,
};

async function openTimeline() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><App /></QueryClientProvider>);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Deployments" }));
  return user;
}

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(desktop.listProjects).mockResolvedValue([project]);
  vi.mocked(desktop.listSnapshots).mockResolvedValue([]);
  vi.mocked(desktop.listDeployments).mockResolvedValue([workflow, preview]);
  vi.mocked(desktop.onSnapshotCaptured).mockResolvedValue(vi.fn());
});

afterEach(cleanup);

describe("deployment timeline", () => {
  it("filters by provider and status and returns focus when Escape closes details", async () => {
    const user = await openTimeline();
    const workflowButton = await screen.findByRole("button", { name: /Build cargo package/ });
    const provider = screen.getByRole("combobox", { name: "Provider" });
    const status = screen.getByRole("combobox", { name: "Status" });
    await user.selectOptions(provider, "vercel");
    expect(screen.queryByRole("button", { name: /Build cargo package/ })).toBeNull();
    await user.selectOptions(status, "success");
    expect(screen.getByText("No deployments match these filters.")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Clear filters" }));
    const restoredWorkflow = screen.getByRole("button", { name: /Build cargo package/ });
    expect(restoredWorkflow).not.toBe(workflowButton);
    await user.click(restoredWorkflow);
    const drawer = screen.getByRole("dialog", { name: "Build cargo package" });
    expect(within(drawer).getByText("abcdef012345")).toBeTruthy();
    expect(within(drawer).queryByRole("link")).toBeNull();
    fireEvent(drawer, new Event("cancel", { cancelable: true }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(restoredWorkflow);
  });

  it("keeps cached history and reports provider outcomes separately", async () => {
    const fresh = { ...workflow, external_id: "workflow:124", title: "New deployment" };
    vi.mocked(desktop.refreshDeployments).mockImplementation(async () => {
      vi.mocked(desktop.listDeployments).mockResolvedValue([fresh, workflow, preview]);
      return [
        { provider: "gh", imported: 1, error: null },
        { provider: "vercel", imported: 0, error: "auth_required" },
      ];
    });
    const user = await openTimeline();
    expect(await screen.findByRole("button", { name: /Preview deployment/ })).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Refresh history" }));
    expect(desktop.refreshDeployments).toHaveBeenCalledWith(project.id, null);
    expect(await screen.findByRole("button", { name: /New deployment/ })).toBeTruthy();
    expect(screen.getByText("Sign in to the provider CLI and try again.")).toBeTruthy();
    expect(screen.getByRole("button", { name: /Preview deployment/ })).toBeTruthy();
    await user.selectOptions(screen.getByRole("combobox", { name: "Provider" }), "gh");
    await user.click(screen.getByRole("button", { name: "Refresh GitHub" }));
    expect(desktop.refreshDeployments).toHaveBeenLastCalledWith(project.id, "gh");
  });

  it("reads cached history without invoking provider tools for an untrusted project", async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([{ ...project, trusted: false }]);
    const user = await openTimeline();
    expect(await screen.findByRole("button", { name: /Build cargo package/ })).toBeTruthy();
    const refresh = screen.getByRole<HTMLButtonElement>("button", { name: "Refresh history" });
    expect(refresh.disabled).toBe(true);
    await user.click(refresh);
    expect(desktop.refreshDeployments).not.toHaveBeenCalled();
  });

  it("shows records saved before a refresh was interrupted", async () => {
    const saved = { ...workflow, external_id: "workflow:125", title: "Saved before revocation" };
    vi.mocked(desktop.refreshDeployments).mockImplementation(async () => {
      vi.mocked(desktop.listDeployments).mockResolvedValue([saved, workflow, preview]);
      throw new Error("Folder trust was revoked.");
    });
    const user = await openTimeline();
    await screen.findByRole("button", { name: /Build cargo package/ });
    await user.click(screen.getByRole("button", { name: "Refresh history" }));
    expect(await screen.findByText("Folder trust was revoked.")).toBeTruthy();
    expect(await screen.findByRole("button", { name: /Saved before revocation/ })).toBeTruthy();
  });

  it("keeps refresh disabled when returning to a project that is still syncing", async () => {
    let finish!: (value: []) => void;
    vi.mocked(desktop.refreshDeployments).mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const user = await openTimeline();
    await user.click(screen.getByRole("button", { name: "Refresh history" }));
    await user.click(screen.getByRole("button", { name: "Overview" }));
    await user.click(screen.getByRole("button", { name: "Deployments" }));
    const pending = screen.getByRole<HTMLButtonElement>("button", { name: "Refreshing…" });
    expect(pending.disabled).toBe(true);
    expect(desktop.refreshDeployments).toHaveBeenCalledTimes(1);
    finish([]);
    expect(await screen.findByRole("button", { name: "Refresh history" })).toBeTruthy();
  });

  it("treats provider status casing as display formatting, not a separate filter", async () => {
    vi.mocked(desktop.listDeployments).mockResolvedValue([
      workflow,
      { ...preview, state: "SUCCESS" },
    ]);
    const user = await openTimeline();
    await screen.findByRole("button", { name: /Build cargo package/ });
    const status = screen.getByRole("combobox", { name: "Status" });
    expect(within(status).getAllByRole("option", { name: "Success" })).toHaveLength(1);
    await user.selectOptions(status, "success");
    expect(screen.getByRole("button", { name: /Build cargo package/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /Preview deployment/ })).toBeTruthy();
  });
});
