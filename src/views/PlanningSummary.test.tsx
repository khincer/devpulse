import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ProjectTask } from "../desktop";
import { PlanningSummary } from "./PlanningSummary";

const plan = vi.hoisted(() => ({ tasks: [] as ProjectTask[] }));
vi.mock("../desktop", () => ({ desktop: { getProjectPlan: async () => ({ tasks: plan.tasks, milestones: [] }) } }));
beforeEach(() => { plan.tasks = []; });
afterEach(cleanup);

function mount() {
  render(<QueryClientProvider client={new QueryClient()}>
    <PlanningSummary projectId="p" onOpenPlan={() => undefined} />
  </QueryClientProvider>);
}
function reminded(title: string, at: number): ProjectTask {
  return {
    id: title, project_id: "p", revision: 1, created_at: "", updated_at: "",
    input: {
      title, details: "", status: "todo", due_date: null, milestone_id: null,
      reminder: { at: new Date(at).toISOString(), zone: "UTC", offset_minutes: 0 },
    },
  };
}

it("links empty planning summary to Plan", async () => {
  mount();
  expect(await screen.findByText("No upcoming tasks.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Open plan" })).toBeTruthy();
});

it("shows the next future reminder instead of one that already fired", async () => {
  plan.tasks = [reminded("Fired", Date.now() - 86_400_000), reminded("Later", Date.now() + 86_400_000)];
  mount();
  expect(await screen.findByText(/Next reminder: Later/)).toBeTruthy();
  expect(screen.queryByText(/Next reminder: Fired/)).toBeNull();
});
