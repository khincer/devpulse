import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { TaskSessions } from "./TaskSessions";

const project = vi.hoisted(() => ({ trusted: false }));
vi.mock("../desktop", () => ({ desktop: {
  getSessionGrant: async () => null,
  getClaudeReadiness: async () => ({ state: "gate_closed", version: null, verified_version: "2.1.350", not_passed_on: [] }),
  getProjectPlan: async () => ({ milestones: [], tasks: [{ id: "t", input: { title: "Task" } }] }),
  listCodingSessions: async () => [],
  listProjects: async () => [{ id: "p", name: "Demo", root_path: "D:/demo", trusted: project.trusted }],
} }));
afterEach(cleanup);

function mount() {
  render(<QueryClientProvider client={new QueryClient()}><TaskSessions projectId="p" taskId="t" /></QueryClientProvider>);
}

it("requires folder trust before a session can be prepared", async () => {
  project.trusted = false;
  mount();
  expect(await screen.findByText(/Trust this folder/)).toBeTruthy();
  expect((screen.getByRole("button", { name: "New session" }) as HTMLButtonElement).disabled).toBe(true);
});

it("labels the simulation and says what it does before it is turned on", async () => {
  project.trusted = true;
  mount();
  await screen.findByText("No linked sessions.");
  await userEvent.click(screen.getByRole("button", { name: "New session" }));
  expect(await screen.findByText("Simulation")).toBeTruthy();
  expect(screen.getByText(/edits only a private temporary file/)).toBeTruthy();
  expect(await screen.findByRole("button", { name: "Enable simulated sessions" })).toBeTruthy();
});
