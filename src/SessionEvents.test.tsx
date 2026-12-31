import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { App } from "./App";

const backend = vi.hoisted(() => ({ notify: (_project: string | null) => {} }));
vi.mock("./desktop", () => ({ desktop: {
  listProjects: async () => [],
  onSnapshotCaptured: async () => () => undefined,
  onPlanningChanged: async () => () => undefined,
  onSessionsChanged: async (notify: typeof backend.notify) => { backend.notify = notify; return () => undefined; },
  listReminderInbox: async () => [],
} }));
afterEach(cleanup);

const own = (project: string) => [["coding-sessions", project], ["session-grant", project, "claude"], ["session-snapshot", project, "s"]];

it("reads again only what belongs to the project whose sessions changed", async () => {
  const client = new QueryClient();
  const keys = [...own("p"), ...own("other"), ["session-approvals"]];
  for (const key of keys) client.setQueryData(key, []);
  const outdated = () => keys.filter((key) => client.getQueryState(key)?.isInvalidated);
  render(<QueryClientProvider client={client}><App /></QueryClientProvider>);
  await act(async () => { backend.notify("p"); });
  await waitFor(() => expect(outdated()).toEqual([...own("p"), ["session-approvals"]]));
  await act(async () => { backend.notify(null); });
  await waitFor(() => expect(outdated()).toEqual(keys));
});
