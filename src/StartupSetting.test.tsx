import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { StartupSetting } from "./StartupSetting";

afterEach(cleanup);

function renderSetting(initial: { available: boolean; enabled: boolean }) {
  const getState = vi.fn().mockResolvedValue(initial);
  const setEnabled = vi.fn();
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}>
    <StartupSetting getState={getState} setEnabled={setEnabled} />
  </QueryClientProvider>);
  return { setEnabled, user: userEvent.setup() };
}

it("leaves startup off until requested and shows the state confirmed by Windows", async () => {
  const { user, setEnabled } = renderSetting({ available: true, enabled: false });
  const toggle = (await screen.findByRole("checkbox", { name: "Start with Windows" })) as HTMLInputElement;
  expect(toggle.checked).toBe(false);
  expect(setEnabled).not.toHaveBeenCalled();

  setEnabled.mockResolvedValueOnce({ available: true, enabled: true });
  await user.click(toggle);
  await waitFor(() => expect(toggle.checked).toBe(true));
  expect(setEnabled).toHaveBeenNthCalledWith(1, true);

  setEnabled.mockResolvedValueOnce({ available: true, enabled: false });
  await user.click(toggle);
  await waitFor(() => expect(toggle.checked).toBe(false));
  expect(setEnabled).toHaveBeenNthCalledWith(2, false);
});

it("does not allow development and portable builds to register startup", async () => {
  const { setEnabled } = renderSetting({ available: false, enabled: false });
  const toggle = (await screen.findByRole("checkbox", { name: "Start with Windows" })) as HTMLInputElement;
  await screen.findByText("Available in the installed Windows app.");
  expect(toggle.disabled).toBe(true);
  expect(setEnabled).not.toHaveBeenCalled();
});

it("shows a failed update without replacing the prior state", async () => {
  const { user, setEnabled } = renderSetting({ available: true, enabled: true });
  setEnabled.mockRejectedValueOnce(new Error("Windows startup could not be updated."));
  const toggle = (await screen.findByRole("checkbox", { name: "Start with Windows" })) as HTMLInputElement;
  await user.click(toggle);

  expect((await screen.findByRole("alert")).textContent).toContain("Windows startup could not be updated.");
  expect(toggle.checked).toBe(true);
  expect(toggle.disabled).toBe(false);
});
