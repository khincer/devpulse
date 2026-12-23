import { expect, it, vi } from "vitest";
import { desktop } from "./desktop";
import { errorCode } from "./desktopError";

vi.mock("./bindings", () => ({
  commands: {
    stopCodingSession: async () => ({ status: "error", error: "conflict" }),
    listSessionApprovals: async () => { throw new Error("ipc missing"); },
  },
  events: {},
}));

it("keeps the backend error code beside its message", async () => {
  const error = await desktop.stopCodingSession("p", "s", "k").catch((reason: unknown) => reason);
  expect((error as Error).message).toBe("This item changed. Reload and try again.");
  expect(errorCode(error)).toBe("conflict");
});

it("does not invent a code when the backend never answered", async () => {
  const error = await desktop.listSessionApprovals().catch((reason: unknown) => reason);
  expect(error).toBeInstanceOf(Error);
  expect(errorCode(error)).toBeUndefined();
});
