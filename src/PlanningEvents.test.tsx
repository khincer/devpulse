import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { App } from "./App";
import type { ReminderOccurrence } from "./desktop";

const backend = vi.hoisted(() => ({
  notify: (_project: string | null) => {},
  reads: 0,
  initial: undefined as unknown as Promise<ReminderOccurrence[]>,
}));
vi.mock("./desktop", () => ({desktop: {
  listProjects: async () => [],
  onSnapshotCaptured: async () => () => undefined,
  onSessionsChanged: async () => () => undefined,
    onPlanningChanged: async (notify: typeof backend.notify) => { backend.notify = notify; return () => undefined; },
  listReminderInbox: async () => ++backend.reads === 1 ? backend.initial : [{
    id: "fresh", project_id: "p", task_id: "t", reminder_revision: 1,
    title: "Newly due reminder", scheduled_at: "2026-12-22T12:00:00Z",
    processed_at: "2026-12-22T12:00:01Z", acknowledged_at: null, actionable: true,
  }],
}}));
afterEach(cleanup);
it("does not reuse an inbox read that started before a reminder was committed", async () => {
  let finishInitial!: (value: ReminderOccurrence[]) => void;
  backend.initial = new Promise(resolve => { finishInitial = resolve; });
  backend.reads = 0;
  const client = new QueryClient({defaultOptions: {queries: {retry: false}}});
  render(<QueryClientProvider client={client}><App /></QueryClientProvider>);
  await userEvent.click(screen.getByRole("button", {name: "Reminders"}));
  await screen.findByText("Loading reminders…");
  await act(() => { backend.notify(null); });
  expect(await screen.findByText("Newly due reminder")).toBeTruthy();
  await act(() => { finishInitial([]); });
  expect(screen.queryByText("No reminders to review.")).toBeNull();
});
