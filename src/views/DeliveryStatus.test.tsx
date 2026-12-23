import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { desktop } from "../desktop";
import { DesktopRequestError } from "../desktopError";
import { DeliveryStatus } from "./DeliveryStatus";

vi.mock("../desktop", () => ({ desktop: { getProjectActivity: vi.fn() } }));

const project = { id: "one", name: "Devpulse", root_path: "C:\\Devpulse", trusted: true };
const run = { run_id: "229", attempt: 1, workflow_name: "Test and deploy", pr_number: 57 };
const checked_at = "2026-12-02T15:00:00Z";
const read = vi.mocked(desktop.getProjectActivity);
type Status = Awaited<ReturnType<typeof desktop.getProjectActivity>>["status"];

function open(trusted = true) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}>
    <DeliveryStatus project={{ ...project, trusted }} onOpenRun={vi.fn()} />
  </QueryClientProvider>);
  return client;
}

beforeEach(() => read.mockReset());
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

it.each<{ status: Status; label: RegExp }>([
  { status: { kind: "pr_ci", run }, label: /PR CI running.*PR #57/ },
  { status: { kind: "deployment_ci", run }, label: /Deployment CI running/ },
  { status: { kind: "deploying", run, target: null, step: null }, label: /Deploying.*Target unavailable.*Step unavailable/ },
])("names the observed delivery phase $status.kind", async ({ status, label }) => {
  read.mockResolvedValue({ status, checked_at });
  open();
  expect(await screen.findByRole("button", { name: label })).toBeTruthy();
});

it("does not call GitHub activity for an untrusted project", () => {
  open(false);
  expect(screen.getByText("Trust this folder to check delivery activity.")).toBeTruthy();
  expect(read).not.toHaveBeenCalled();
});

it("does not claim Idle after a failed check and shows the last successful observation", async () => {
  read.mockResolvedValueOnce({ status: { kind: "idle" }, checked_at });
  read.mockRejectedValueOnce(new Error("Rate limited"));
  const client = open();
  expect(await screen.findByText("Idle")).toBeTruthy();
  await act(async () => { await client.invalidateQueries({ queryKey: ["project-activity", project.id] }); });
  expect(await screen.findByText("Couldn't load")).toBeTruthy();
  expect(screen.getByText(/Last successful check/)).toBeTruthy();
  expect(screen.queryByText("Idle")).toBeNull();
  expect(screen.getByRole("status").textContent).toContain("(stale)");
  expect(screen.getByRole("status").querySelector("time")?.dateTime).toBe(checked_at);
});

it("keeps the last good check when the provider returns an unavailable observation", async () => {
  read.mockResolvedValueOnce({ status: { kind: "idle" }, checked_at });
  read.mockResolvedValueOnce({ status: { kind: "unavailable" }, checked_at: "2026-12-02T15:01:00Z" });
  const client = open();
  expect(await screen.findByText("Idle")).toBeTruthy();
  await act(async () => { await client.invalidateQueries({ queryKey: ["project-activity", project.id] }); });
  expect(await screen.findByText("Couldn't load")).toBeTruthy();
  expect(screen.getByText(/Last successful check/)).toBeTruthy();
  expect(screen.getByRole("status").querySelector("time")?.dateTime).toBe(checked_at);
});

it("pauses activity checks while hidden and refreshes as soon as it is visible", async () => {
  vi.useFakeTimers();
  const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
  read.mockResolvedValue({ status: { kind: "idle" }, checked_at });
  open();
  await act(async () => { await vi.advanceTimersByTimeAsync(120_000); });
  expect(read).not.toHaveBeenCalled();
  await act(async () => {
    visibility.mockReturnValue("visible");
    document.dispatchEvent(new Event("visibilitychange"));
  });
  expect(read).toHaveBeenCalledTimes(1);
  let resume!: () => void;
  read.mockImplementationOnce(() => new Promise((resolve) => {
    resume = () => resolve({ status: { kind: "idle" }, checked_at });
  }));
  await act(async () => {
    visibility.mockReturnValue("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
    await vi.advanceTimersByTimeAsync(60_000);
  });
  expect(read).toHaveBeenCalledTimes(1);
  await act(async () => {
    visibility.mockReturnValue("visible");
    document.dispatchEvent(new Event("visibilitychange"));
  });
  expect(read).toHaveBeenCalledTimes(2);
  expect(screen.queryByText("Idle")).toBeNull();
  await act(async () => { resume(); await vi.advanceTimersByTimeAsync(1); });
});

const card = () => screen.getByRole("region", { name: "Delivery activity" });
const refresh = (client: QueryClient) =>
  act(async () => { await client.invalidateQueries({ queryKey: ["project-activity", project.id] }); });

it("says what to add when delivery is not configured", async () => {
  read.mockRejectedValueOnce(new DesktopRequestError("activity_not_configured", "Not set up."));
  open();
  expect(await screen.findByText("Not configured")).toBeTruthy();
  expect(screen.getByRole("status").textContent).toContain(".devpulse/activity.json");
  expect(screen.queryByText("Couldn't load")).toBeNull();
  expect(screen.queryByRole("button")).toBeNull();
});

it("explains a failed load and retries it", async () => {
  read.mockRejectedValueOnce(new DesktopRequestError("activity_unavailable", "GitHub Actions activity is unavailable."));
  read.mockResolvedValueOnce({ status: { kind: "idle" }, checked_at });
  open();
  expect(await screen.findByText("Couldn't load")).toBeTruthy();
  expect(screen.getByText("GitHub Actions activity is unavailable.")).toBeTruthy();
  expect(screen.queryByText("Not configured")).toBeNull();
  await act(async () => { screen.getByRole("button", { name: "Retry delivery check" }).click(); });
  expect(await screen.findByText("Idle")).toBeTruthy();
});

it("highlights only when an observed delivery state changes", async () => {
  const deploying = (step: string): Status => ({ kind: "deploying", run, target: "Staging", step });
  read.mockResolvedValueOnce({ status: { kind: "idle" }, checked_at });
  const client = open();
  expect(await screen.findByText("Idle")).toBeTruthy();
  const highlighted = () => card().classList.contains("delivery-changed");
  expect(highlighted()).toBe(false);

  read.mockRejectedValueOnce(new Error("Rate limited"));
  await refresh(client);
  expect(highlighted()).toBe(false);
  read.mockResolvedValueOnce({ status: { kind: "idle" }, checked_at });
  await refresh(client);
  expect(await screen.findByText("Idle")).toBeTruthy();
  expect(highlighted()).toBe(false);

  read.mockResolvedValueOnce({ status: deploying("Build"), checked_at });
  await refresh(client);
  expect(await screen.findByRole("button", { name: /Build/ })).toBeTruthy();
  expect(highlighted()).toBe(true);
  // jsdom has no CSS animations, so React listens for the prefixed event name here.
  fireEvent(card(), new Event("webkitAnimationEnd", { bubbles: true }));
  expect(highlighted()).toBe(false);

  read.mockResolvedValueOnce({ status: deploying("Publish"), checked_at });
  await refresh(client);
  expect(await screen.findByRole("button", { name: /Publish/ })).toBeTruthy();
  expect(highlighted()).toBe(false);
});
