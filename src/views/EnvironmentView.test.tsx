import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { desktop } from "../desktop";
import { EnvironmentView } from "./EnvironmentView";
import { GlobalEnvironment } from "./GlobalEnvironment";

vi.mock("../desktop", () => ({ desktop: { inspectEnvironment: vi.fn() } }));

const project = { id: "project", name: "workbench", root_path: "C:\\projects\\workbench", trusted: true };

afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

it("lets the project panel collapse and keeps it closed after rescan", async () => {
  vi.mocked(desktop.inspectEnvironment)
    .mockResolvedValueOnce({
      files: [{ name: ".env", entries: [{ name: "API_TOKEN", has_value: true }, { name: "API_URL", has_value: false }] }],
      os_names: ["LOCALAPPDATA"],
    })
    .mockResolvedValueOnce({ files: [], os_names: ["USERPROFILE"] });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const user = userEvent.setup();

  render(<QueryClientProvider client={client}><EnvironmentView project={project} /></QueryClientProvider>);

  const env = await screen.findByText("Project .env files", { selector: "summary, summary *" });
  const envPanel = env.closest("details");
  const rescan = screen.getByRole("button", { name: "Rescan keys" });

  expect(envPanel?.open).toBe(true);
  expect(screen.getByText("API_TOKEN")).toBeTruthy();
  expect(screen.getByText("Set")).toBeTruthy();
  expect(screen.getByText("Empty")).toBeTruthy();
  // Process-wide names moved to Settings.
  expect(screen.queryByText("LOCALAPPDATA")).toBeNull();
  expect(screen.queryByText("OS environment names")).toBeNull();

  await user.tab();
  expect(document.activeElement).toBe(rescan);
  await user.tab();
  expect(document.activeElement).toBe(env.closest("summary"));
  await user.click(env);
  expect(envPanel?.open).toBe(false);

  await user.click(rescan);
  await waitFor(() => expect(desktop.inspectEnvironment).toHaveBeenNthCalledWith(2, "project"));
  await waitFor(() => expect(screen.queryByText("API_TOKEN")).toBeNull());
  expect(envPanel?.open).toBe(false);
});

it("lists the process environment names on their own, without values", async () => {
  vi.mocked(desktop.inspectEnvironment).mockResolvedValue({ files: [], os_names: ["PATH", "TEMP"] });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });

  render(<QueryClientProvider client={client}><GlobalEnvironment project={project} /></QueryClientProvider>);

  expect(await screen.findByText("PATH")).toBeTruthy();
  expect(screen.getByText("TEMP")).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Global environment" })).toBeTruthy();
});
