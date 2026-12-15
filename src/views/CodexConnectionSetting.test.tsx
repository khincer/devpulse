import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import type { CodexConnection } from "../desktop";
import { CodexConnectionSetting } from "./CodexConnectionSetting";

afterEach(cleanup);

function renderSetting(initial: CodexConnection) {
  const getState = vi.fn().mockResolvedValue(initial);
  const connect = vi.fn();
  const disconnect = vi.fn();
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}>
    <CodexConnectionSetting getState={getState} connect={connect} disconnect={disconnect} />
  </QueryClientProvider>);
  return { connect, disconnect, user: userEvent.setup() };
}

it("offers to connect when Codex is installed but Devpulse is not registered", async () => {
  const { user, connect } = renderSetting("not_connected");
  expect(await screen.findByText("Not connected")).toBeTruthy();
  expect(connect).not.toHaveBeenCalled();

  connect.mockResolvedValueOnce("connected");
  await user.click(screen.getByRole("button", { name: "Connect to Codex" }));
  expect(await screen.findByText("Connected")).toBeTruthy();
  expect(connect).toHaveBeenCalledTimes(1);
  expect(screen.getByRole("button", { name: "Disconnect" })).toBeTruthy();
});

it("disconnects on request", async () => {
  const { user, disconnect } = renderSetting("connected");
  expect(await screen.findByText("Connected")).toBeTruthy();

  disconnect.mockResolvedValueOnce("not_connected");
  await user.click(screen.getByRole("button", { name: "Disconnect" }));
  expect(await screen.findByText("Not connected")).toBeTruthy();
});

it("offers to reconnect when Codex points at a different Devpulse install", async () => {
  const { user, connect } = renderSetting("stale");
  expect(await screen.findByText(/different Devpulse install/)).toBeTruthy();

  connect.mockResolvedValueOnce("connected");
  await user.click(screen.getByRole("button", { name: "Reconnect" }));
  expect(await screen.findByText("Connected")).toBeTruthy();
});

it("explains a missing Codex CLI and offers no action that cannot work", async () => {
  renderSetting("codex_missing");
  expect(await screen.findByText(/Codex was not found on PATH/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Connect to Codex" })).toBeNull();
});

it("explains a missing helper", async () => {
  renderSetting("helper_missing");
  expect(await screen.findByText(/helper was not found/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Connect to Codex" })).toBeNull();
});

it("keeps the state and shows the manual command when Codex rejects the change", async () => {
  const { user, connect } = renderSetting("not_connected");
  connect.mockRejectedValueOnce(new Error("Codex did not accept the change."));
  await user.click(await screen.findByRole("button", { name: "Connect to Codex" }));

  expect((await screen.findByRole("alert")).textContent).toContain("Codex did not accept the change.");
  await waitFor(() => expect(screen.getByText("Not connected")).toBeTruthy());
  expect(screen.getByText(/codex mcp add devpulse/)).toBeTruthy();
});
