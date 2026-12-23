import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ProjectTask } from "../desktop";
import { PlanningSummary } from "./PlanningSummary";

const plan = vi.hoisted(() => ({ tasks: [] as ProjectTask[] }));
vi.mock("../desktop", () => ({ desktop: { getProjectPlan: async () => ({ tasks: plan.tasks, milestones: [] }) } }));
beforeEach(() => { plan.tasks = []; });
afterEach(cleanup);

function mount(onAddTask = vi.fn()) {
  render(<QueryClientProvider client={new QueryClient()}>
    <PlanningSummary projectId="p" onOpenPlan={() => undefined} onAddTask={onAddTask} />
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

it("offers one next step when the plan is empty", async () => {
  const onAddTask = vi.fn();
  mount(onAddTask);
  expect(await screen.findByText("No tasks yet")).toBeTruthy();
  expect(screen.queryByText(/open tasks|overdue|upcoming/i)).toBeNull();
  expect(screen.queryByRole("button", { name: "Open plan" })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Add a task" }));
  expect(onAddTask).toHaveBeenCalledTimes(1);
});

it("counts overdue tasks only when there are some", async () => {
  const late = reminded("Late", Date.now() + 86_400_000);
  plan.tasks = [{ ...late, input: { ...late.input, due_date: "2020-01-01" } }];
  mount();
  expect(await screen.findByText(/1 open task/)).toBeTruthy();
  expect(screen.getByText(/1 overdue/)).toBeTruthy();
  cleanup();
  plan.tasks = [reminded("Later", Date.now() + 86_400_000)];
  mount();
  expect(await screen.findByText("1 open task")).toBeTruthy();
  expect(screen.queryByText(/overdue/)).toBeNull();
  expect(screen.getByRole("button", { name: "Open plan" })).toBeTruthy();
});

it("shows the next future reminder instead of one that already fired", async () => {
  plan.tasks = [reminded("Fired", Date.now() - 86_400_000), reminded("Later", Date.now() + 86_400_000)];
  mount();
  expect(await screen.findByText(/Next reminder: Later/)).toBeTruthy();
  expect(screen.queryByText(/Next reminder: Fired/)).toBeNull();
});
