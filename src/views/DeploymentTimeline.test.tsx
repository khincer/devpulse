import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { desktop } from "../desktop";
import { DeploymentTimeline } from "./DeploymentTimeline";

vi.mock("../desktop", () => ({
  desktop: {
    getStartupState: async () => ({ available: false, enabled: false }),
    listProjects: vi.fn(),
    getProjectAgentSharing: async () => false,
    listSnapshots: vi.fn(),
    listDeployments: vi.fn(),
    getProjectActivity: vi.fn(),
    getProjectNote: vi.fn().mockResolvedValue(null),
    refreshDeployments: vi.fn(),
    onSessionsChanged: async () => () => undefined,
    onPlanningChanged: async () => () => undefined,
    getProjectPlan: async () => ({ tasks: [], milestones: [] }),
    onSnapshotCaptured: vi.fn(),
    getTerraformCheck: async () => null,
    onTerraformCheckChanged: async () => () => undefined,
  },
}));

const project = {
  id: "project",
  name: "workbench",
  root_path: "C:\\projects\\workbench",
  trusted: true,
};

const deployment = {
  provider: "gh" as const,
  external_id: "deployment:123",
  title: "Main deployment",
  state: "success",
  occurred_at: new Date(2026, 10, 28, 14).toISOString(),
  environment: null,
  revision: "abcdef012345",
  url: "https://github.com/example/workbench/actions/runs/123",
};

const preview = {
  ...deployment,
  provider: "vercel" as const,
  external_id: "preview:45",
  title: "Preview deployment",
  state: "failed",
  occurred_at: new Date(2026, 10, 28, 13).toISOString(),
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
  vi.setSystemTime(new Date(2026, 10, 28, 16));
  vi.resetAllMocks();
  vi.mocked(desktop.listProjects).mockResolvedValue([project]);
  vi.mocked(desktop.listSnapshots).mockResolvedValue([]);
  vi.mocked(desktop.listDeployments).mockResolvedValue([deployment, preview]);
  vi.mocked(desktop.getProjectActivity).mockResolvedValue({
    status: { kind: "idle" }, checked_at: new Date().toISOString(),
  });
  vi.mocked(desktop.getProjectNote).mockResolvedValue(null);
  vi.mocked(desktop.onSnapshotCaptured).mockResolvedValue(vi.fn());
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("deployment timeline", () => {
  it("filters by provider and status and returns focus when Escape closes details", async () => {
    const user = await openTimeline();
    const deploymentButton = await screen.findByRole("button", { name: /Main deployment/ });
    const provider = screen.getByRole("combobox", { name: "Provider" });
    const status = screen.getByRole("combobox", { name: "Status" });
    await user.selectOptions(provider, "vercel");
    expect(screen.queryByRole("button", { name: /Main deployment/ })).toBeNull();
    await user.selectOptions(status, "success");
    expect(screen.getByText("No deployments match these filters.")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Clear filters" }));
    const restoredDeployment = screen.getByRole("button", { name: /Main deployment/ });
    expect(restoredDeployment).not.toBe(deploymentButton);
    await user.click(restoredDeployment);
    const drawer = screen.getByRole("dialog", { name: "Main deployment" });
    expect(within(drawer).getByText("abcdef012345")).toBeTruthy();
    expect(within(drawer).queryByRole("link")).toBeNull();
    fireEvent(drawer, new Event("cancel", { cancelable: true }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(restoredDeployment);
  });

  it("keeps cached history and reports provider outcomes separately", async () => {
    const fresh = { ...deployment, external_id: "deployment:124", title: "New deployment" };
    vi.mocked(desktop.refreshDeployments).mockImplementation(async () => {
      vi.mocked(desktop.listDeployments).mockResolvedValue([fresh, deployment, preview]);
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
    expect(await screen.findByRole("button", { name: /Main deployment/ })).toBeTruthy();
    const refresh = screen.getByRole<HTMLButtonElement>("button", { name: "Refresh history" });
    expect(refresh.disabled).toBe(true);
    await user.click(refresh);
    expect(desktop.refreshDeployments).not.toHaveBeenCalled();
  });

  it("shows records saved before a refresh was interrupted", async () => {
    const saved = { ...deployment, external_id: "deployment:125", title: "Saved before revocation" };
    vi.mocked(desktop.refreshDeployments).mockImplementation(async () => {
      vi.mocked(desktop.listDeployments).mockResolvedValue([saved, deployment, preview]);
      throw new Error("Folder trust was revoked.");
    });
    const user = await openTimeline();
    await screen.findByRole("button", { name: /Main deployment/ });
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
      deployment,
      { ...preview, state: "SUCCESS" },
    ]);
    const user = await openTimeline();
    await screen.findByRole("button", { name: /Main deployment/ });
    const status = screen.getByRole("combobox", { name: "Status" });
    expect(within(status).getAllByRole("option", { name: "Success" })).toHaveLength(1);
    await user.selectOptions(status, "success");
    expect(screen.getByRole("button", { name: /Main deployment/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /Preview deployment/ })).toBeTruthy();
  });

  it("resets the row page when navigating days, changing filters, or returning to Today", async () => {
    const rows = Array.from({ length: 26 }, (_, index) => ({
      ...deployment,
      external_id: `deployment:${index + 1}`,
      title: `Deployment number ${index + 1}`,
      occurred_at: new Date(2026, 10, 28, 14, 59 - index).toISOString(),
    }));
    vi.mocked(desktop.listDeployments).mockResolvedValue([
      ...rows,
      { ...preview, title: "Yesterday's deployment", occurred_at: new Date(2026, 10, 27, 14).toISOString() },
    ]);
    const user = await openTimeline();
    expect(await screen.findByText("Deployment number 1")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Yesterday's deployment/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /Deployment number 26/ })).toBeNull();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Next day" }).disabled).toBe(true);
    await user.click(screen.getByRole("button", { name: "Next page" }));
    expect(screen.getByRole("button", { name: /Deployment number 26/ })).toBeTruthy();
    await user.selectOptions(screen.getByRole("combobox", { name: "Provider" }), "gh");
    expect(screen.getByText("Page 1 of 2")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Next page" }));
    await user.click(screen.getByRole("button", { name: "Previous day" }));
    expect(screen.getByText("No deployments match these filters.")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Clear filters" }));
    expect(screen.getByRole("button", { name: /Yesterday's deployment/ })).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Today" }));
    expect(screen.getByText("Page 1 of 2")).toBeTruthy();
  });

  it("shows providers as one line of icons labelled with their record counts", async () => {
    await openTimeline();
    await screen.findByRole("button", { name: /Main deployment/ });
    const line = screen.getByRole("group", { name: "Providers" });
    const labels = within(line).getAllByRole("img").map((icon) => icon.getAttribute("aria-label"));
    expect(labels).toEqual([
      "GitHub · 1 record", "Vercel · 1 record", "Railway · no records yet", "AWS · no records yet",
    ]);
  });

  it("marks unlinked providers on the icon instead of printing a row per provider", async () => {
    vi.mocked(desktop.refreshDeployments).mockResolvedValue([
      { provider: "gh", imported: 1, error: null },
      { provider: "railway", imported: 0, error: "not_configured" },
      { provider: "vercel", imported: 0, error: "auth_required" },
    ]);
    const user = await openTimeline();
    await screen.findByRole("button", { name: /Main deployment/ });
    await user.click(screen.getByRole("button", { name: "Refresh history" }));
    const line = screen.getByRole("group", { name: "Providers" });
    expect(await within(line).findByRole("img", { name: "Railway · not linked" })).toBeTruthy();
    expect(within(line).getByRole("img", { name: "Vercel · sign-in needed" })).toBeTruthy();
    expect(screen.queryByText("This provider is not linked or configured for the project.")).toBeNull();
    expect(screen.queryByText(/records? synced/)).toBeNull();
    // A real problem still gets visible text.
    expect(screen.getByText("Sign in to the provider CLI and try again.")).toBeTruthy();
  });

  it("says no provider is linked instead of showing zero deployments", async () => {
    vi.mocked(desktop.listDeployments).mockResolvedValue([]);
    vi.mocked(desktop.refreshDeployments).mockResolvedValue(
      (["gh", "vercel", "railway", "aws"] as const).map((provider) => ({ provider, imported: 0, error: "not_configured" })),
    );
    const user = await openTimeline();
    await screen.findByText("No saved deployments for this day. Refresh history to check providers.");
    expect(screen.queryByText("Successful")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Refresh history" }));
    expect(await screen.findByText("No deployment provider is linked to this project.")).toBeTruthy();
  });

  it("does not ask for another refresh after the providers answered", async () => {
    vi.mocked(desktop.listDeployments).mockResolvedValue([]);
    vi.mocked(desktop.refreshDeployments).mockResolvedValue([
      { provider: "gh", imported: 0, error: null },
      { provider: "aws", imported: 0, error: "not_configured" },
    ]);
    const user = await openTimeline();
    await user.click(await screen.findByRole("button", { name: "Refresh history" }));
    expect(await screen.findByText("No saved deployments for this day.")).toBeTruthy();
  });

  it("summarises the latest deployment of each environment beside the history", async () => {
    const production = { ...deployment, environment: "production" };
    const olderProduction = {
      ...deployment, external_id: "deployment:122", state: "failed", environment: "production",
      occurred_at: new Date(2026, 10, 27, 9).toISOString(),
    };
    vi.mocked(desktop.listDeployments).mockResolvedValue([olderProduction, production, preview]);
    await openTimeline();
    await screen.findByRole("button", { name: /Main deployment/ });
    const card = screen.getByRole("region", { name: "Latest by environment" });
    const rows = within(card).getAllByRole("listitem");
    expect(rows).toHaveLength(2);
    expect(within(rows[0]).getByText("production")).toBeTruthy();
    expect(within(rows[0]).getByText("Success")).toBeTruthy();
    expect(within(rows[0]).getByText("2 in 7 days")).toBeTruthy();
    expect(within(rows[1]).getByText("preview")).toBeTruthy();
    expect(within(rows[1]).getByText("Failed")).toBeTruthy();
  });

  it("omits the environment card when no record names an environment", async () => {
    vi.mocked(desktop.listDeployments).mockResolvedValue([deployment]);
    await openTimeline();
    await screen.findByRole("button", { name: /Main deployment/ });
    expect(screen.queryByRole("region", { name: "Latest by environment" })).toBeNull();
  });

  it("puts the day controls and both filters in one toolbar and shows only the time in rows", async () => {
    await openTimeline();
    const row = await screen.findByRole("button", { name: /Main deployment/ });
    const toolbar = screen.getByRole("toolbar", { name: "Deployment day and filters" });
    expect(within(toolbar).getByRole("button", { name: "Previous day" })).toBeTruthy();
    expect(within(toolbar).getByRole("combobox", { name: "Provider" })).toBeTruthy();
    expect(within(toolbar).getByRole("combobox", { name: "Status" })).toBeTruthy();
    const time = row.querySelector("time")!;
    expect(time.textContent).toBe(new Intl.DateTimeFormat(undefined, { timeStyle: "short" }).format(new Date(deployment.occurred_at)));
  });

  it("follows today across midnight until a day is selected", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 10, 28, 23, 59, 59));
    const client = new QueryClient({ defaultOptions: { queries: { staleTime: Infinity } } });
    client.setQueryData(["deployments", project.id], [
      deployment,
      { ...preview, title: "New calendar day", occurred_at: new Date(2026, 10, 29, 0).toISOString() },
    ]);
    render(<QueryClientProvider client={client}><DeploymentTimeline project={project} /></QueryClientProvider>);
    expect(screen.getByRole("button", { name: /Main deployment/ })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /New calendar day/ })).toBeNull();
    act(() => vi.advanceTimersByTime(1000));
    expect(screen.getByRole("button", { name: /New calendar day/ })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Previous day" }));
    vi.setSystemTime(new Date(2026, 10, 30, 12));
    act(() => window.dispatchEvent(new Event("focus")));
    expect(screen.getByRole("button", { name: /Main deployment/ })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Today" }));
    expect(screen.getByText(/No saved deployments for this day/)).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Next day" }).disabled).toBe(true);
  });
});
