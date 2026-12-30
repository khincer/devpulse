import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { SessionProviderKind } from "../desktop";
import { asError, errorCode } from "../desktopError";

/** The version of the terms that the user accepts. The simulation has none. */
const disclosureVersion: Record<SessionProviderKind, number> = { fake: 0, claude: 1 };
const notEnabled: Record<SessionProviderKind, string> = {
  fake: "Devpulse couldn't enable simulated sessions for this project. Check that the folder is still trusted, then try again.",
  claude: "Devpulse couldn't turn on Claude for this project. Check that the folder is still trusted, then try again.",
};

export const sessionGrantKey = (projectId: string, provider: SessionProviderKind) =>
  ["session-grant", projectId, provider] as const;

/** Consent for one provider in one project. It never says anything about another provider. */
export function useSessionConsent(projectId: string, provider: SessionProviderKind, needed: boolean) {
  const client = useQueryClient();
  const queryKey = sessionGrantKey(projectId, provider);
  const grant = useQuery({
    queryKey, queryFn: () => desktop.getSessionGrant(projectId, provider), enabled: needed,
  });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<Error | null>(null);
  const outdated = errorCode(grant.error) === "disclosure_outdated";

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
    enabled: grant.isSuccess && Boolean(grant.data),
    /** Set when the user agreed to other terms than the current ones. */
    outdated: outdated ? grant.error : null,
    isLoading: grant.isLoading,
    /** Whether the answer is known, so that it makes sense to ask. */
    isKnown: grant.isSuccess || outdated,
    saving,
    error: error ?? (outdated ? null : grant.error),
    change,
  };
}

export type SessionConsent = ReturnType<typeof useSessionConsent>;
