import { expect, it, vi } from "vitest";
import { desktop } from "./desktop";
import { errorCode } from "./desktopError";

vi.mock("./bindings", () => ({
  commands: {
    stopCodingSession: async () => ({ status: "error", error: "conflict" }),
    getClaudeReadiness: async () => { throw new Error("ipc missing"); },
    startCodingSession: async () => ({ status: "error", error: "consent_required" }),
    removeProject: async (id: string) => ({ status: "error", error: id }),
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

it("says that sessions were turned off when a project could not be removed after that", async () => {
  for (const code of ["project_sessions_active", "project_removal_failed"]) {
    const error = await desktop.removeProject(code).catch((reason: unknown) => reason);
    expect((error as Error).message).toMatch(/wasn't removed.*Sessions are now turned off for this project/);
  }
  const unsure = await desktop.removeProject("project_removal_unconfirmed").catch((reason: unknown) => reason);
  expect((unsure as Error).message).toMatch(/wasn't removed.*couldn't confirm that sessions were turned off/);
  expect((unsure as Error).message).not.toMatch(/now turned off/);
});

it("asks for consent without naming one provider", async () => {
  const error = await desktop.startCodingSession("p", "t", "claude", "k", "x").catch((reason: unknown) => reason);
  expect((error as Error).message).toMatch(/turned on/);
  expect((error as Error).message).not.toMatch(/simulat/i);
});

it("reports a readiness check that never answered as an error", async () => {
  await expect(desktop.getClaudeReadiness()).rejects.toThrow("The desktop backend is unavailable.");
});
