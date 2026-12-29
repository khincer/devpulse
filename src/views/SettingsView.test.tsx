import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { desktop } from "../desktop";
import { SettingsView } from "./SettingsView";

vi.mock("../desktop", () => ({
  desktop: {
    getCodexConnection: vi.fn(),
    connectCodex: vi.fn(),
    disconnectCodex: vi.fn(),
    getStartupState: vi.fn(),
    setStartupEnabled: vi.fn(),
    inspectEnvironment: vi.fn(),
    listToolchain: vi.fn(),
  },
}));

const project = { id: "project", name: "workbench", root_path: "C:\\projects\\workbench", trusted: true };
const tool = (name: string, path: string | null, version: string | null, auth_state: "available" | "unavailable" | "not_checked" | "failed" = "not_checked") =>
  ({ name, path, version, version_state: version ? "available" as const : "unavailable" as const, auth_state });

beforeEach(() => {
  vi.mocked(desktop.getCodexConnection).mockResolvedValue("not_connected");
  vi.mocked(desktop.getStartupState).mockResolvedValue({ available: true, enabled: false });
  vi.mocked(desktop.inspectEnvironment).mockResolvedValue({ files: [], os_names: ["PATH", "TEMP", "USERPROFILE"] });
  vi.mocked(desktop.listToolchain).mockResolvedValue([
    tool("git", "C:\\Git\\git.exe", "2.54.0"),
    tool("gh", "C:\\gh\\gh.exe", "2.62.0", "available"),
    tool("railway", null, null),
    tool("mystery", "C:\\bin\\mystery.exe", "1.0.0"),
  ]);
});

afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

function show(withProject = true) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><SettingsView project={withProject ? project : undefined} /></QueryClientProvider>);
  return userEvent.setup();
}

const tabs = () => within(screen.getByRole("tablist", { name: "Settings sections" }));

it("offers four tabs and opens on General with only that panel shown", async () => {
  show();
  for (const name of ["General", "Agents", "Toolchain", "Environment"]) {
    expect(tabs().getByRole("tab", { name })).toBeTruthy();
  }
  expect(tabs().getByRole("tab", { name: "General" }).getAttribute("aria-selected")).toBe("true");
  expect(screen.getByRole("tabpanel", { name: "General" })).toBeTruthy();
  expect(await screen.findByRole("checkbox", { name: "Start with Windows" })).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Codex connection" })).toBeNull();
  expect(screen.queryByRole("heading", { name: "Global environment" })).toBeNull();
});

it("shows the Codex connection on the Agents tab", async () => {
  const user = show();
  await user.click(tabs().getByRole("tab", { name: "Agents" }));
  expect(screen.getByRole("tabpanel", { name: "Agents" })).toBeTruthy();
  expect(await screen.findByRole("heading", { name: "Codex connection" })).toBeTruthy();
  expect(await screen.findByText("Not connected")).toBeTruthy();
  expect(screen.queryByRole("checkbox", { name: "Start with Windows" })).toBeNull();
});

it("moves between tabs with the arrow keys and keeps only the selected tab in the tab order", async () => {
  const user = show();
  const general = tabs().getByRole("tab", { name: "General" });
  general.focus();
  expect(general.getAttribute("tabindex")).toBe("0");
  expect(tabs().getByRole("tab", { name: "Agents" }).getAttribute("tabindex")).toBe("-1");
  await user.keyboard("{ArrowRight}");
  expect(tabs().getByRole("tab", { name: "Agents" }).getAttribute("aria-selected")).toBe("true");
  expect(document.activeElement).toBe(tabs().getByRole("tab", { name: "Agents" }));
  await user.keyboard("{ArrowLeft}{ArrowLeft}");
  // Wraps from the first tab to the last.
  expect(tabs().getByRole("tab", { name: "Environment" }).getAttribute("aria-selected")).toBe("true");
  await user.keyboard("{Home}");
  expect(tabs().getByRole("tab", { name: "General" }).getAttribute("aria-selected")).toBe("true");
  await user.keyboard("{End}");
  expect(tabs().getByRole("tab", { name: "Environment" }).getAttribute("aria-selected")).toBe("true");
});

it("shows each tool as a row with its version, path and authentication state", async () => {
  const user = show();
  await user.click(tabs().getByRole("tab", { name: "Toolchain" }));
  const summary = await screen.findByLabelText("Toolchain summary");
  expect(within(summary).getByText("Tools on PATH").previousElementSibling?.textContent).toBe("3");
  expect(within(summary).getByText("Not found").previousElementSibling?.textContent).toBe("1");
  expect(within(summary).getByText("Auth probed OK").previousElementSibling?.textContent).toBe("1");

  const cards = within(screen.getByRole("list", { name: "CLI inventory" })).getAllByRole("listitem");
  expect(cards).toHaveLength(4);
  const git = within(cards[0]);
  expect(git.getByText("git")).toBeTruthy();
  expect(git.getByText("v2.54.0")).toBeTruthy();
  expect(git.getByText("C:\\Git\\git.exe")).toBeTruthy();
  expect(git.getByText("Auth: Not checked")).toBeTruthy();
  expect(within(cards[1]).getByText("Auth: Available")).toBeTruthy();
  const missing = within(cards[2]);
  expect(missing.getByText("Not found")).toBeTruthy();
  expect(missing.getByText("Install it and probe again.")).toBeTruthy();
  expect(cards[2].getAttribute("data-state")).toBe("missing");
});

it("gives known tools a brand icon and unknown tools the generic one, never as readable text", async () => {
  const user = show();
  await user.click(tabs().getByRole("tab", { name: "Toolchain" }));
  const cards = within(await screen.findByRole("list", { name: "CLI inventory" })).getAllByRole("listitem");
  expect(cards[0].querySelector("[data-icon='git']")).toBeTruthy();
  expect(cards[1].querySelector("[data-icon='gh']")).toBeTruthy();
  expect(cards[2].querySelector("[data-icon='railway']")).toBeTruthy();
  expect(cards[3].querySelector("[data-icon='generic']")).toBeTruthy();
  expect(cards[0].querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
});

it("says which check failed when a tool does not report its version", async () => {
  vi.mocked(desktop.listToolchain).mockResolvedValue([
    { name: "vercel", path: "C:\\vercel.exe", version: null, version_state: "failed", auth_state: "not_checked" },
  ]);
  const user = show();
  await user.click(tabs().getByRole("tab", { name: "Toolchain" }));
  expect(await screen.findByText("Version: Check failed")).toBeTruthy();
});

it("names the Windows startup setting once and says where project sharing is turned on", async () => {
  const user = show();
  expect(await screen.findAllByRole("region", { name: "Windows startup" })).toHaveLength(1);
  await user.click(tabs().getByRole("tab", { name: "Agents" }));
  expect(screen.getByRole("region", { name: "Codex connection" }).textContent).toContain("in its project settings");
});

it("probes the tools again on request", async () => {
  const user = show();
  await user.click(tabs().getByRole("tab", { name: "Toolchain" }));
  await screen.findByRole("list", { name: "CLI inventory" });
  await user.click(screen.getByRole("button", { name: "Probe tools" }));
  await waitFor(() => expect(desktop.listToolchain).toHaveBeenCalledTimes(2));
});

it("says when no tools were reported", async () => {
  vi.mocked(desktop.listToolchain).mockResolvedValue([]);
  const user = show();
  await user.click(tabs().getByRole("tab", { name: "Toolchain" }));
  expect(await screen.findByText("No tools were reported.")).toBeTruthy();
  expect(screen.queryByLabelText("Toolchain summary")).toBeNull();
});

it("lists environment names with a count and filters them as the user types", async () => {
  const user = show();
  await user.click(tabs().getByRole("tab", { name: "Environment" }));
  expect(await screen.findByRole("heading", { name: "Global environment" })).toBeTruthy();
  expect(await screen.findByText("PATH")).toBeTruthy();
  expect(screen.getByText("3 names")).toBeTruthy();
  const search = screen.getByRole("searchbox", { name: "Search names" });
  await user.type(search, "te");
  expect(screen.getByText("TEMP")).toBeTruthy();
  expect(screen.queryByText("PATH")).toBeNull();
  await user.clear(search);
  await user.type(search, "zzz");
  expect(screen.getByText("No names match.")).toBeTruthy();
});

it("asks for a project before listing environment names", async () => {
  const user = show(false);
  await user.click(tabs().getByRole("tab", { name: "Environment" }));
  expect(screen.getByText("Register a project folder to list the environment names.")).toBeTruthy();
  expect(desktop.inspectEnvironment).not.toHaveBeenCalled();
});
