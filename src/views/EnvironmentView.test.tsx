import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { desktop } from "../desktop";
import { EnvironmentView } from "./EnvironmentView";

vi.mock("../desktop", () => ({ desktop: { inspectEnvironment: vi.fn() } }));

const project = { id: "project", name: "workbench", root_path: "C:\\projects\\workbench", trusted: true };

afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

it("lets each environment panel collapse independently and stay closed after rescan", async () => {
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
  const os = screen.getByText("OS environment names", { selector: "summary, summary *" });
  const envPanel = env.closest("details");
  const osPanel = os.closest("details");
  const rescan = screen.getByRole("button", { name: "Rescan keys" });

  expect(envPanel?.open).toBe(true);
  expect(osPanel?.open).toBe(true);
  expect(screen.getByText("API_TOKEN")).toBeTruthy();
  expect(screen.getByText("Set")).toBeTruthy();
  expect(screen.getByText("Empty")).toBeTruthy();
  expect(screen.getByText("LOCALAPPDATA")).toBeTruthy();

  await user.tab();
  expect(document.activeElement).toBe(rescan);
  await user.tab();
  expect(document.activeElement).toBe(env.closest("summary"));
  await user.click(env);
  expect(envPanel?.open).toBe(false);
  expect(osPanel?.open).toBe(true);

  await user.tab();
  expect(document.activeElement).toBe(os.closest("summary"));
  await user.click(os);
  expect(osPanel?.open).toBe(false);
  expect(envPanel?.open).toBe(false);

  await user.click(rescan);
  await waitFor(() => expect(desktop.inspectEnvironment).toHaveBeenNthCalledWith(2, "project"));
  expect(await screen.findByText("USERPROFILE")).toBeTruthy();
  expect(envPanel?.open).toBe(false);
  expect(osPanel?.open).toBe(false);
  expect(screen.queryByText("API_TOKEN")).toBeNull();
});
