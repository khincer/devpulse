import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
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

const key = (name: string, has_value = true) => ({ name, has_value });
const inspection = {
  files: [{
    name: ".env",
    entries: [
      key("AI_MODEL"), key("AI_KEY", false), key("AUTH0_DOMAIN"), key("AUTH0_ID"), key("APP_MODE"), key("DEBUG", false),
    ],
  }],
  os_names: ["LOCALAPPDATA"],
};

function show(data = inspection) {
  vi.mocked(desktop.inspectEnvironment).mockResolvedValue(data);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><EnvironmentView project={project} /></QueryClientProvider>);
  return userEvent.setup();
}

const keysRegion = () => within(screen.getByRole("region", { name: "Project .env files" }));
const groupSummary = (name: string) => screen.getByText(name, { selector: "summary b" }).closest("summary")!;

it("groups keys by prefix, counting the empty ones, and keeps process names out", async () => {
  show();
  await screen.findByText("AI_MODEL");
  expect(groupSummary("AI_").textContent).toContain("2 keys");
  expect(groupSummary("AI_").textContent).toContain("1 empty");
  expect(groupSummary("AUTH0_").textContent).toContain("2 keys");
  expect(groupSummary("AUTH0_").textContent).not.toContain("empty");
  // Single-key prefixes are gathered instead of getting a section each.
  expect(groupSummary("Other").textContent).toContain("2 keys");
  expect(screen.queryByText("LOCALAPPDATA")).toBeNull();
});

it("opens the first two groups and lets the user open or close any group", async () => {
  const user = show();
  await screen.findByText("AI_MODEL");
  expect(groupSummary("AI_").closest("details")!.open).toBe(true);
  expect(groupSummary("AUTH0_").closest("details")!.open).toBe(true);
  expect(groupSummary("Other").closest("details")!.open).toBe(false);
  await user.click(groupSummary("Other"));
  expect(groupSummary("Other").closest("details")!.open).toBe(true);
  await user.click(groupSummary("AI_"));
  expect(groupSummary("AI_").closest("details")!.open).toBe(false);
});

it("searches keys case-insensitively, expands every match and says when nothing matches", async () => {
  const user = show();
  await screen.findByText("AI_MODEL");
  const search = screen.getByRole("searchbox", { name: "Search keys" });
  await user.type(search, "debug");
  expect(keysRegion().getByText("DEBUG")).toBeTruthy();
  expect(keysRegion().queryByText("AI_MODEL")).toBeNull();
  expect(groupSummary("Other").closest("details")!.open).toBe(true);
  await user.clear(search);
  await user.type(search, "zzz");
  expect(keysRegion().getByText("No keys match.")).toBeTruthy();
});

it("filters by state with counts on the buttons", async () => {
  const user = show();
  await screen.findByText("AI_MODEL");
  const filter = screen.getByRole("group", { name: "Filter by state" });
  expect(within(filter).getByRole("button", { name: "All 6" }).getAttribute("aria-pressed")).toBe("true");
  expect(within(filter).getByRole("button", { name: "Set 4" })).toBeTruthy();
  await user.click(within(filter).getByRole("button", { name: "Empty 2" }));
  expect(keysRegion().getByText("AI_KEY")).toBeTruthy();
  expect(keysRegion().getByText("DEBUG")).toBeTruthy();
  expect(keysRegion().queryByText("AI_MODEL")).toBeNull();
});

it("summarises the project and lists the keys that need a value", async () => {
  show();
  await screen.findByText("AI_MODEL");
  const tiles = screen.getByLabelText("Environment summary");
  expect(within(tiles).getByText("Keys").previousElementSibling?.textContent).toBe("6");
  expect(within(tiles).getByText("Empty").previousElementSibling?.textContent).toBe("2");
  const attention = screen.getByRole("region", { name: "Needs attention" });
  expect(within(attention).getByText("AI_KEY")).toBeTruthy();
  expect(within(attention).getByText("DEBUG")).toBeTruthy();
  expect(within(attention).queryByText("AI_MODEL")).toBeNull();
  expect(screen.getByText("Values are never displayed. Only keys and whether they are set are shown.")).toBeTruthy();
});

it("says so when every key has a value", async () => {
  show({ files: [{ name: ".env", entries: [key("A_ONE"), key("A_TWO")] }], os_names: [] });
  await screen.findByText("A_ONE");
  expect(within(screen.getByRole("region", { name: "Needs attention" })).getByText("Every key has a value.")).toBeTruthy();
});

it("switches between files from the files list", async () => {
  const user = show({
    files: [
      { name: ".env", entries: [key("ONE_A"), key("ONE_B")] },
      { name: ".env.staging", entries: [key("TWO_A"), key("TWO_B", false)] },
    ],
    os_names: [],
  });
  await screen.findByText("ONE_A");
  const files = screen.getByRole("region", { name: "Files" });
  expect(within(files).getByRole("button", { name: /^\.env 2 keys$/ }).getAttribute("aria-pressed")).toBe("true");
  await user.click(within(files).getByRole("button", { name: /\.env\.staging/ }));
  expect(screen.getByText("TWO_A")).toBeTruthy();
  expect(screen.queryByText("ONE_A")).toBeNull();
  // The attention list covers every file and names the file when there are several.
  expect(within(screen.getByRole("region", { name: "Needs attention" })).getByText(".env.staging")).toBeTruthy();
});

it("rescans from the header and replaces the keys", async () => {
  vi.mocked(desktop.inspectEnvironment)
    .mockResolvedValueOnce({ files: [{ name: ".env", entries: [key("API_TOKEN"), key("API_URL", false)] }], os_names: [] })
    .mockResolvedValueOnce({ files: [], os_names: [] });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const user = userEvent.setup();
  render(<QueryClientProvider client={client}><EnvironmentView project={project} /></QueryClientProvider>);
  await screen.findByText("API_TOKEN");
  await user.click(screen.getByRole("button", { name: "Rescan keys" }));
  await waitFor(() => expect(desktop.inspectEnvironment).toHaveBeenNthCalledWith(2, "project"));
  await waitFor(() => expect(screen.queryByText("API_TOKEN")).toBeNull());
  expect(screen.getByText("No readable .env files found in the project root.")).toBeTruthy();
});

it("lists the process environment names on their own, without values", async () => {
  vi.mocked(desktop.inspectEnvironment).mockResolvedValue({ files: [], os_names: ["PATH", "TEMP"] });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });

  render(<QueryClientProvider client={client}><GlobalEnvironment project={project} /></QueryClientProvider>);

  expect(await screen.findByText("PATH")).toBeTruthy();
  expect(screen.getByText("TEMP")).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Global environment" })).toBeTruthy();
});
