import { screen, waitFor } from "@testing-library/react";
import { expect } from "vitest";

/** Whether a click on this Approve once would count. */
export function canApprove(control: HTMLElement) {
  return !control.matches(":disabled") && control.getAttribute("aria-disabled") !== "true";
}

/** The first Approve once, when the short wait after a request appears is over. */
export async function approveOnce() {
  await waitFor(() => expect(screen.getAllByRole("button", { name: "Approve once" }).some(canApprove)).toBe(true),
    { timeout: 4000 });
  return screen.getAllByRole("button", { name: "Approve once" })[0] as HTMLButtonElement;
}
