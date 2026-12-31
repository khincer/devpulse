import { Fragment, useId, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { ClaudeReadiness } from "../desktop";
import { ErrorNotice } from "../ui";
import type { SessionConsent } from "./sessionConsent";

/**
 * Checking runs the installed Claude Code, which is slow. So it happens once each time the form opens,
 * and again only when the user asks.
 */
export function useClaudeReadiness(needed: boolean) {
  return useQuery({
    queryKey: ["claude-readiness"], queryFn: desktop.getClaudeReadiness, enabled: needed,
    staleTime: Infinity, gcTime: 0, retry: false, refetchOnWindowFocus: false, refetchOnReconnect: false,
  });
}

/** Why Claude cannot be used, or null when it can. */
export function explainReadiness({ state, version, verified_version: verified }: ClaudeReadiness): ReactNode {
  switch (state) {
    case "not_installed":
      return "Claude Code isn't installed. Install it, then check again.";
    case "unsupported_install":
      return "Devpulse needs the native Claude Code for Windows.";
    case "not_signed_in":
      return <>Claude Code isn't signed in. Run <code>claude auth login</code> in a terminal, then check again.</>;
    case "unsupported_sign_in":
      return <>Devpulse uses only a Claude subscription sign-in, so it won't use the current one. Run <code>claude auth login</code> in a terminal, then check again.</>;
    case "version_not_verified":
      return `${version ? `Claude Code ${version}` : "This version of Claude Code"} hasn't been verified with Devpulse yet. ${verified.includes(",") ? "Verified versions" : "Verified version"}: ${verified}.`;
    case "untrusted_executable":
      return "Devpulse couldn't confirm that this Claude Code comes from Anthropic, so it won't run it.";
    case "unsupported_config_folder":
      // Devpulse reads the variable of its own process, so a change needs a restart.
      return <>Devpulse can't use the folder set in <code>CLAUDE_CONFIG_DIR</code>, and it won't use another sign-in instead. Fix or remove that variable, restart Devpulse, then check again.</>;
    case "helper_missing":
      return "Part of Devpulse is missing, so it can't run Claude. Reinstall Devpulse.";
    case "check_failed":
      return "The check of Claude Code didn't finish. Check again.";
    case "gate_closed":
      return "Claude sessions are not available in this version of Devpulse.";
    case "ready":
      return null;
  }
}

/** Says which settings for the network Claude Code isn't given. Only their names are known here. */
function NetworkNote({ names }: { names: string[] }) {
  const [is, it] = names.length === 1 ? ["is", "it"] : ["are", "them"];
  return (
    <p>
      {names.map((name, index) => (
        <Fragment key={name}>
          {index === 0 ? "" : index === names.length - 1 ? " and " : ", "}<code>{name}</code>
        </Fragment>
      ))}
      {` ${is} set on this computer, but Devpulse doesn't pass ${it} to Claude Code. If your network needs ${it}, Claude may not be able to connect.`}
    </p>
  );
}

/** Whether the latest check finished and found that Claude can be used. A failed one keeps its older answer. */
export function isClaudeReady(check: ReturnType<typeof useClaudeReadiness>) {
  return check.isSuccess && !check.isFetching && check.data.state === "ready";
}

/** Says whether Claude can be used in a project, and asks for consent once it can. */
export function ClaudeAccess({ check, consent, onAct }: {
  check: ReturnType<typeof useClaudeReadiness>;
  consent: SessionConsent;
  /** Called with the used control before it is disabled. */
  onAct?: (control: HTMLElement) => void;
}) {
  const id = useId();
  const problem = check.isSuccess ? explainReadiness(check.data) : null;
  const ready = isClaudeReady(check);
  const status = check.isFetching ? "Checking Claude Code…"
    : problem ? problem
    : consent.isLoading ? "Loading the consent for this project…"
    : consent.enabled ? "Claude is on for this project."
    : check.isError ? null
    : consent.outdated ? consent.outdated
    : consent.isKnown ? "Read this before you allow Claude in this project." : null;

  return (
    <>
      <p role="status">{status}</p>
      {check.isSuccess && !check.isFetching && check.data.not_passed_on.length > 0
        ? <NetworkNote names={check.data.not_passed_on} /> : null}
      <ErrorNotice error={check.isFetching ? null : check.error} />
      {problem || check.isError ? (
        <button type="button" className="button secondary compact" disabled={check.isFetching} onClick={(event) => {
          onAct?.(event.currentTarget);
          void check.refetch();
        }}>{check.isFetching ? "Checking…" : "Check again"}</button>
      ) : null}
      {ready && consent.isKnown && !consent.enabled ? (
        <>
          <ul className="claude-terms">
            <li>Claude can read files in this project without asking, and what it reads is sent to Anthropic. Devpulse blocks common secret files such as <code>.env</code>, but not every secret.</li>
            <li>Every edit needs your approval. Claude can't run commands or browse the web.</li>
            <li>Runs count toward your Claude plan. If extra usage is turned on for your account, they can also cost money.</li>
            <li>Stopping a run doesn't undo edits you approved.</li>
            <li>Devpulse keeps the conversation on this computer for 30 days. Claude Code keeps its own copy.</li>
          </ul>
          <button type="button" className="button secondary compact" disabled={consent.saving} onClick={(event) => {
            onAct?.(event.currentTarget);
            void consent.change(true);
          }}>Allow Claude in this project</button>
        </>
      ) : null}
      {consent.enabled ? (
        <>
          <p id={id}>Turning Claude off also stops its running sessions in this project. Sessions from before can't be continued afterwards, even if you allow Claude again.</p>
          <button type="button" className="button secondary compact" aria-describedby={id} disabled={consent.saving}
            onClick={(event) => {
              onAct?.(event.currentTarget);
              void consent.change(false);
            }}>Turn off Claude for this project</button>
        </>
      ) : null}
      <ErrorNotice error={consent.error} />
    </>
  );
}
