import type { SessionApproval, SessionEvent, SessionSnapshot } from "../desktop";

const settledStates = ["idle", "interrupted", "failed"];

/** A settled run has ended: it cannot be stopped or answered. */
export function isSettled(state: string) {
  return settledStates.includes(state);
}

/** A closed request keeps its place in the history, but not the change it proposed. */
const close = (approval: SessionApproval, state: "resolved" | "unavailable"): SessionApproval =>
  ({ ...approval, state, detail: null });

/**
 * Projects events newer than the snapshot cursor onto it. Sequences are compared as BigInt, and gaps are
 * normal because the log is shared by all sessions. Approval revisions are not reproduced: claiming a reply
 * bumps them without an event, so callers refetch approvals before replying.
 */
export function reduceSessionEvents(snapshot: SessionSnapshot, events: SessionEvent[]): SessionSnapshot {
  const next = structuredClone(snapshot);
  const { session, cursor } = next;
  for (const event of events) {
    if (event.session_id !== session.id || event.project_id !== session.project_id
      || event.schema_version > cursor.schema_version || !/^\d+$/.test(event.seq)) {
      throw new Error("Activity identity changed. Reload session.");
    }
    const seq = BigInt(event.seq);
    if (seq <= BigInt(cursor.after_seq)) continue;
    if (seq > BigInt(cursor.as_of_seq)) throw new Error("Activity cursor changed. Reload session.");

    const { payload } = event;
    session.run_id = event.run_id;
    session.revision += 1;
    if (payload.type === "state_changed") {
      session.state = payload.state;
      session.outcome = payload.outcome;
      if (isSettled(payload.state)) {
        next.approvals = next.approvals.map((item) =>
          item.state === "pending" ? close(item, "unavailable") : item);
      } else if (payload.state === "unknown") {
        // Nobody can answer now, so storage has already deleted any proposed change. A Claude
        // request that arrived as an event never had one here, but is closed all the same.
        next.approvals = next.approvals.map((item) =>
          item.state === "pending" && (item.detail || session.provider === "claude") ? close(item, "unavailable") : item);
      }
    } else if (payload.type === "approval_asked") {
      const { approval } = payload;
      session.state = "awaiting_approval";
      next.approvals = [...next.approvals.filter((item) => item.id !== approval.id), approval];
    } else if (payload.type === "approval_resolved") {
      const { approval_id } = payload;
      next.approvals = next.approvals.map((item) =>
        item.id === approval_id ? close(item, "resolved") : item);
    } else if (payload.type === "approval_withdrawn") {
      const { approval_id } = payload;
      next.approvals = next.approvals.map((item) =>
        item.id === approval_id ? close(item, "unavailable") : item);
    } else if (payload.type === "conversation_started") {
      session.conversation_started = true;
    }
    cursor.after_seq = event.seq;
  }
  return next;
}

export function isNewerSequence(candidate: string, current: string) {
  return BigInt(candidate) > BigInt(current);
}
