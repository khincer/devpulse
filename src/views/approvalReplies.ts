import { useState, type RefObject } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { Decision, SessionApproval, WithdrawnReason } from "../desktop";
import { asError } from "../desktopError";
import { useFocusReturn } from "./focusReturn";
import { useRetainedKeys } from "./retainedKeys";

const notApplied: Record<WithdrawnReason, string> = {
  expired: "the request had expired",
  connection_lost: "the run was ending",
  check_failed: "Devpulse couldn't confirm that Claude is still allowed in this project",
  target_changed: "the file changed after it was shown",
};

/** Answers approvals only while the request is still the one the user read. */
export function useApprovalReplies(fallback: RefObject<HTMLElement | null>) {
  const client = useQueryClient();
  const approvals = useQuery({
    queryKey: ["session-approvals"],
    queryFn: desktop.listSessionApprovals,
    refetchOnWindowFocus: "always",
    staleTime: 0,
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<Error | null>(null);
  const returnFocusTo = useFocusReturn(busy, fallback);
  const keys = useRetainedKeys();

  async function reply(item: SessionApproval, decision: Decision, control: HTMLElement) {
    const request = [item.id, item.run_id, item.revision, decision].join("/");
    returnFocusTo(control);
    setBusy(true);
    setError(null);
    try {
      const latest = await approvals.refetch();
      if (latest.error) throw latest.error;
      const current = latest.data?.some((candidate) => candidate.id === item.id
        && candidate.revision === item.revision && candidate.run_id === item.run_id && candidate.state === "pending");
      if (!current) throw new Error("This approval changed. Review the current request.");
      const outcome = await desktop.replySessionApproval(
        item.project_id, item.session_id, item.id, item.revision, keys.keyFor(request), decision,
      );
      keys.succeeded(request);
      if (outcome.status === "not_applied") {
        setError(new Error(`Your answer was not applied because ${notApplied[outcome.reason]}. Nothing was approved.`));
      } else if (decision === "once" && outcome.status !== "applied") {
        setError(new Error("The request was denied. Nothing was approved."));
      }
    } catch (reason) {
      keys.failed(request, reason);
      setError(asError(reason, "Approval failed."));
    }
    // A failed reply may still have changed the request, so everything that shows it is read again.
    await Promise.all(["session-approvals", "coding-sessions", "session-snapshot"].map((key) =>
      client.invalidateQueries({ queryKey: [key] })));
    setBusy(false);
  }

  return { approvals, busy, error, reply };
}
