import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { TaskSessions } from "./TaskSessions";

vi.mock("../desktop", () => ({ desktop: {
  getSessionGrant: async () => null,
  listCodingSessions: async () => [],
  listProjects: async () => [{ id: "p", name: "Demo", root_path: "D:/demo", trusted: false }],
} }));
afterEach(cleanup);

it("requires folder trust and labels simulation without launching", async () => {
  render(<QueryClientProvider client={new QueryClient()}><TaskSessions projectId="p" taskId="t" /></QueryClientProvider>);
  expect(await screen.findByText(/Trust this folder/)).toBeTruthy();
  expect(screen.getByText(/edits only a private temporary file/)).toBeTruthy();
});
