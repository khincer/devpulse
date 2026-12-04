import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { desktop } from "../desktop";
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
  expect(screen.getByText("Delivery activity unavailable")).toBeTruthy();
  expect(read).not.toHaveBeenCalled();
});

it("does not claim Idle after a failed check and shows the last successful observation", async () => {
  read.mockResolvedValueOnce({ status: { kind: "idle" }, checked_at });
  read.mockRejectedValueOnce(new Error("Rate limited"));
  const client = open();
  expect(await screen.findByText("Idle")).toBeTruthy();
  await act(async () => { await client.invalidateQueries({ queryKey: ["project-activity", project.id] }); });
  expect(await screen.findByText(/Delivery activity unavailable.*Last successful check/)).toBeTruthy();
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
  expect(await screen.findByText(/Delivery activity unavailable.*Last successful check/)).toBeTruthy();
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
