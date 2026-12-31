import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ClaudeReadiness } from "../desktop";
import { ClaudeAccess, useClaudeReadiness } from "./ClaudeAccess";
import { useSessionConsent } from "./sessionConsent";

const backend = vi.hoisted(() => ({
  readiness: { state: "ready", version: "2.1.350", verified_version: "2.1.350", not_passed_on: [] } as ClaudeReadiness,
  checks: 0,
  release: null as (() => void) | null,
  hold: false,
  broken: false,
  granted: false,
  outdated: false,
  refusal: null as Error | null,
  ignored: false,
  consents: [] as unknown[][],
}));
vi.mock("../desktop", () => ({ desktop: {
  getClaudeReadiness: async () => {
    backend.checks += 1;
    if (backend.hold) await new Promise<void>((resolve) => { backend.release = resolve; });
    if (backend.broken) throw new Error("The desktop backend is unavailable.");
    return backend.readiness;
  },
  getSessionGrant: async () => {
    await new Promise((resolve) => setTimeout(resolve, 5));
    if (backend.outdated) throw Object.assign(new Error("What you agree to has changed."), { code: "disclosure_outdated" });
    return backend.granted ? { project_id: "p", provider: "claude", generation: "g", root: "D:/demo" } : null;
  },
  setSessionEnabled: async (...consent: unknown[]) => {
    backend.consents.push(consent);
    if (backend.refusal) throw backend.refusal;
    if (backend.ignored) return null;
    backend.outdated = false;
    backend.granted = consent[2] as boolean;
    return backend.granted ? { project_id: "p", provider: "claude", generation: "g", root: "D:/demo" } : null;
  },
} }));

beforeEach(() => Object.assign(backend, {
  readiness: { state: "ready", version: "2.1.350", verified_version: "2.1.350", not_passed_on: [] },
  checks: 0, release: null, hold: false, broken: false, granted: false, outdated: false, refusal: null, ignored: false, consents: [],
}));
afterEach(cleanup);

function Harness() {
  const check = useClaudeReadiness(true);
  const consent = useSessionConsent("p", "claude", true);
  return <ClaudeAccess check={check} consent={consent} />;
}
function mount() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><Harness /></QueryClientProvider>);
  return client;
}
const allow = () => screen.findByRole("button", { name: "Allow Claude in this project" });
const status = () => screen.getByRole("status").textContent;

it.each<[ClaudeReadiness["state"], string | null, string]>([
  ["not_installed", null, "Claude Code isn't installed. Install it, then check again."],
  ["unsupported_install", null, "Devpulse needs the native Claude Code for Windows."],
  ["not_signed_in", "2.1.350", "Claude Code isn't signed in. Run claude auth login in a terminal, then check again."],
  ["unsupported_sign_in", "2.1.350",
    "Devpulse uses only a Claude subscription sign-in, so it won't use the current one. Run claude auth login in a terminal, then check again."],
  ["version_not_verified", "2.2.0",
    "Claude Code 2.2.0 hasn't been verified with Devpulse yet. Verified version: 2.1.350."],
  ["untrusted_executable", null,
    "Devpulse couldn't confirm that this Claude Code comes from Anthropic, so it won't run it."],
  ["unsupported_config_folder", null,
    "Devpulse can't use the folder set in CLAUDE_CONFIG_DIR, and it won't use another sign-in instead. Fix or remove that variable, restart Devpulse, then check again."],
  ["helper_missing", null, "Part of Devpulse is missing, so it can't run Claude. Reinstall Devpulse."],
  ["check_failed", null, "The check of Claude Code didn't finish. Check again."],
])("explains %s and offers only another check", async (state, version, copy) => {
  backend.readiness = { state, version, verified_version: "2.1.350", not_passed_on: [] };
  mount();
  await waitFor(() => expect(status()).toBe(copy));
  expect(screen.getAllByRole("button").map((item) => item.textContent)).toEqual(["Check again"]);
});

it("names every verified version", async () => {
  backend.readiness = { state: "version_not_verified", version: "2.2.0", verified_version: "2.1.350, 2.1.358", not_passed_on: [] };
  mount();
  await waitFor(() => expect(status()).toBe(
    "Claude Code 2.2.0 hasn't been verified with Devpulse yet. Verified versions: 2.1.350, 2.1.358."));
});

const network = /doesn't pass/;

it.each<ClaudeReadiness["state"]>(["ready", "check_failed"])("names a network setting that Claude Code doesn't get: %s", async (state) => {
  backend.readiness = { ...backend.readiness, state, not_passed_on: ["HTTPS_PROXY"] };
  mount();
  const note = await screen.findByText(network);
  expect(note.textContent).toBe(
    "HTTPS_PROXY is set on this computer, but Devpulse doesn't pass it to Claude Code. If your network needs it, Claude may not be able to connect.");
  expect([...note.querySelectorAll("code")].map((name) => name.textContent)).toEqual(["HTTPS_PROXY"]);
});

it("names every network setting that Claude Code doesn't get", async () => {
  backend.readiness = { ...backend.readiness, not_passed_on: ["HTTPS_PROXY", "NO_PROXY", "NODE_EXTRA_CA_CERTS"] };
  mount();
  expect((await screen.findByText(network)).textContent).toBe(
    "HTTPS_PROXY, NO_PROXY and NODE_EXTRA_CA_CERTS are set on this computer, but Devpulse doesn't pass them to Claude Code. If your network needs them, Claude may not be able to connect.");
});

it("says nothing about the network when no setting is left out", async () => {
  mount();
  await allow();
  expect(screen.queryByText(network)).toBeNull();
});

it("checks once, and again only when asked", async () => {
  backend.readiness = { state: "not_installed", version: null, verified_version: "2.1.350", not_passed_on: [] };
  mount();
  const again = await screen.findByRole("button", { name: "Check again" });
  window.dispatchEvent(new Event("focus"));
  document.dispatchEvent(new Event("visibilitychange"));
  expect(backend.checks).toBe(1);

  backend.hold = true;
  await userEvent.click(again);
  await waitFor(() => expect(status()).toBe("Checking Claude Code…"));
  expect(backend.checks).toBe(2);
  expect((screen.getByRole("button", { name: "Checking…" }) as HTMLButtonElement).disabled).toBe(true);
  backend.readiness = { state: "ready", version: "2.1.350", verified_version: "2.1.350", not_passed_on: [] };
  backend.release?.();
  expect(await allow()).toBeTruthy();
});

it("shows all terms before the button that accepts them, and sends their version", async () => {
  mount();
  const button = await allow();
  const terms = screen.getAllByRole("listitem");
  expect(terms.map((item) => item.textContent)).toEqual([
    "Claude can read files in this project without asking, and what it reads is sent to Anthropic. Devpulse blocks common secret files such as .env, but not every secret.",
    "Every edit needs your approval. Claude can't run commands or browse the web.",
    "Runs count toward your Claude plan. If extra usage is turned on for your account, they can also cost money.",
    "Stopping a run doesn't undo edits you approved.",
    "Devpulse keeps the conversation on this computer for 30 days. Claude Code keeps its own copy.",
  ]);
  for (const term of terms) {
    expect(term.compareDocumentPosition(button) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  }
  expect(backend.consents).toEqual([]);
  await userEvent.click(button);
  expect(await screen.findByText(/Claude is on for this project/)).toBeTruthy();
  expect(backend.consents).toEqual([["p", "claude", true, 1]]);
});

it("says that the terms changed when older ones were accepted", async () => {
  backend.outdated = true;
  mount();
  const button = await allow();
  expect(screen.getByText(/What you agree to has changed/)).toBeTruthy();
  await userEvent.click(button);
  await screen.findByText(/Claude is on for this project/);
  expect(screen.queryByText(/What you agree to has changed/)).toBeNull();
});

it("never shows Claude as on after a refusal", async () => {
  backend.refusal = new Error("Trust this folder first.");
  mount();
  await userEvent.click(await allow());
  expect((await screen.findByRole("alert")).textContent).toBe("Trust this folder first.");
  expect(screen.queryByText(/Claude is on for this project/)).toBeNull();
  expect(await allow()).toBeTruthy();
});

it("stays off without an error when the user declines the confirmation", async () => {
  backend.ignored = true;
  mount();
  const button = await allow() as HTMLButtonElement;
  await userEvent.click(button);
  expect(backend.consents).toHaveLength(1);
  await waitFor(() => expect(button.disabled).toBe(false));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(status()).toBe("Read this before you allow Claude in this project.");
});

it("reports a check that fails after it was asked for again", async () => {
  backend.readiness = { state: "not_installed", version: null, verified_version: "2.1.350", not_passed_on: [] };
  mount();
  const again = await screen.findByRole("button", { name: "Check again" });
  backend.broken = true;
  await userEvent.click(again);
  expect((await screen.findByRole("alert")).textContent).toBe("The desktop backend is unavailable.");
  expect(screen.queryByText(/isn't installed/)).toBeNull();
  backend.broken = false;
  backend.readiness = { state: "ready", version: "2.1.350", verified_version: "2.1.350", not_passed_on: [] };
  await userEvent.click(screen.getByRole("button", { name: "Check again" }));
  await allow();
  expect(screen.queryByRole("alert")).toBeNull();
});

it("keeps outdated terms and their button in place while the consent is read again", async () => {
  backend.outdated = true;
  const client = mount();
  const button = await allow();
  button.focus();
  let removed = false;
  const observer = new MutationObserver(() => { removed ||= !button.isConnected; });
  observer.observe(document.body, { childList: true, subtree: true });
  await client.invalidateQueries({ queryKey: ["session-grant"] });
  await waitFor(() => expect(client.isFetching()).toBe(0));
  observer.disconnect();
  expect(removed).toBe(false);
  expect(document.activeElement).toBe(button);
});

it("says before turning Claude off that its running sessions stop", async () => {
  backend.granted = true;
  mount();
  const button = await screen.findByRole("button", { name: "Turn off Claude for this project" });
  const warning = screen.getByText("Turning Claude off also stops its running sessions in this project. Sessions from before can't be continued afterwards, even if you allow Claude again.");
  expect(warning.compareDocumentPosition(button) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(button.getAttribute("aria-describedby")).toBe(warning.id);
});

it("can withdraw consent even when Claude can't be used", async () => {
  backend.granted = true;
  backend.readiness = { state: "not_signed_in", version: "2.1.350", verified_version: "2.1.350", not_passed_on: [] };
  mount();
  await userEvent.click(await screen.findByRole("button", { name: "Turn off Claude for this project" }));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Turn off Claude for this project" })).toBeNull());
  expect(backend.consents).toEqual([["p", "claude", false, 1]]);
});
