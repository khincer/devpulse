import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { SessionGrant, SessionProviderKind } from "../desktop";
import { asError, errorCode } from "../desktopError";

/** The version of the terms that the user accepts. The simulation has none. */
const disclosureVersion: Record<SessionProviderKind, number> = { fake: 0, claude: 1 };
const notEnabled: Record<SessionProviderKind, string> = {
  fake: "Devpulse couldn't enable simulated sessions for this project. Check that the folder is still trusted, then try again.",
  claude: "Devpulse couldn't turn on Claude for this project. Check that the folder is still trusted, then try again.",
};

export const sessionGrantKey = (projectId: string, provider: SessionProviderKind) =>
  ["session-grant", projectId, provider] as const;

/** Consent to other terms than the current ones, which does not count, with what to tell the user. */
type OutdatedConsent = { outdated: string };

/** Outdated consent is an answer and not a failure, so reading it again keeps what is on screen. */
async function readConsent(projectId: string, provider: SessionProviderKind): Promise<SessionGrant | OutdatedConsent | null> {
  try {
    return await desktop.getSessionGrant(projectId, provider);
  } catch (reason) {
    if (reason instanceof Error && errorCode(reason) === "disclosure_outdated") return { outdated: reason.message };
    throw reason;
  }
}

/** Consent for one provider in one project. It never says anything about another provider. */
export function useSessionConsent(projectId: string, provider: SessionProviderKind, needed: boolean) {
  const client = useQueryClient();
  const queryKey = sessionGrantKey(projectId, provider);
  const grant = useQuery({
    queryKey, queryFn: () => readConsent(projectId, provider), enabled: needed,
  });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<Error | null>(null);
  const outdated = grant.data && "outdated" in grant.data ? grant.data.outdated : null;

  async function change(enabled: boolean) {
    setSaving(true);
    setError(null);
    try {
      const current = await desktop.setSessionEnabled(projectId, provider, enabled, disclosureVersion[provider]);
      if (enabled && !current) throw new Error(notEnabled[provider]);
    } catch (reason) {
      setError(asError(reason, "Devpulse couldn't change this setting."));
    }
    // Also after a failure: consent can be withdrawn although a stop was not confirmed.
    await client.invalidateQueries({ queryKey });
    setSaving(false);
  }

  return {
    // A failed read keeps the last answer, which may no longer be true.
    enabled: grant.isSuccess && Boolean(grant.data) && !outdated,
    /** Says that the terms changed, if the user agreed to other ones. */
    outdated,
    /** Identifies this consent. A session can only be continued under the one it started with. */
    generation: grant.data && "generation" in grant.data ? grant.data.generation : null,
    isLoading: grant.isLoading,
    /** Whether the answer is known, so that it makes sense to ask. */
    isKnown: grant.isSuccess,
    saving,
    error: error ?? grant.error,
    change,
  };
}

export type SessionConsent = ReturnType<typeof useSessionConsent>;
