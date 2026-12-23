import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { App } from "./App";
import { desktop } from "./desktop";

vi.mock("./desktop", () => ({
  desktop: {
    listProjects: vi.fn(),
    removeProject: vi.fn(),
    getProjectAgentSharing: async () => false,
    listSnapshots: vi.fn(),
    getProjectNote: async () => null,
    getProjectActivity: async () => null,
    onSessionsChanged: async () => () => undefined,
    onPlanningChanged: async () => () => undefined,
    getProjectPlan: async () => ({ tasks: [], milestones: [] }),
    onSnapshotCaptured: async () => () => undefined,
    getTerraformCheck: async () => null,
    onTerraformCheckChanged: async () => () => undefined,
  },
}));

const gone = { id: "gone", name: "gone-repo", root_path: "C:\\missing", trusted: false };
const kept = { id: "kept", name: "kept-repo", root_path: "C:\\kept", trusted: false };

async function launch() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><App /></QueryClientProvider>);
  await userEvent.click(await screen.findByRole("button", { name: "Project settings" }));
  return client;
}
const remove = () => screen.findByRole("button", { name: "Remove project" });

beforeEach(() => {
  vi.mocked(desktop.listProjects).mockResolvedValue([gone, kept]);
  vi.mocked(desktop.listSnapshots).mockResolvedValue([]);
});
afterEach(() => { cleanup(); vi.resetAllMocks(); });

it("removes the project, its cached data and its sidebar entry", async () => {
  vi.mocked(desktop.removeProject).mockImplementation(async () => {
    vi.mocked(desktop.listProjects).mockResolvedValue([kept]);
    return true;
  });
  const client = await launch();
  expect(screen.getByText("C:\\missing")).toBeTruthy();
  await userEvent.click(await remove());

  expect(await screen.findByRole("heading", { name: "kept-repo" })).toBeTruthy();
  expect(desktop.removeProject).toHaveBeenCalledWith("gone");
  expect(screen.queryByRole("button", { name: /gone-repo/ })).toBeNull();
  await waitFor(() =>
    expect(client.getQueryCache().getAll().filter((query) => query.queryKey[1] === "gone")).toEqual([]));
  expect(document.activeElement?.id).toBe("workspace");
});

it("keeps the project when the confirmation is cancelled", async () => {
  vi.mocked(desktop.removeProject).mockResolvedValue(false);
  await launch();
  await userEvent.click(await remove());

  await waitFor(async () => expect((await remove() as HTMLButtonElement).disabled).toBe(false));
  expect(screen.getByRole("button", { name: "gone-repo" }).getAttribute("aria-current")).toBe("true");
});

it("explains why removal failed and keeps the project", async () => {
  vi.mocked(desktop.removeProject).mockRejectedValue(new Error("Stop this project's active sessions first."));
  await launch();
  await userEvent.click(await remove());

  expect(await screen.findByText("Stop this project's active sessions first.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "gone-repo" }).getAttribute("aria-current")).toBe("true");
});
