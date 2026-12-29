import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { SessionCursor, SessionEvent, SessionPrompt, SessionSnapshot } from "../desktop";
import { asError, errorCode } from "../desktopError";
import { isNewerSequence, reduceSessionEvents } from "./sessionReplay";

const PAGE_SIZE = 100;

type Activity = { events: SessionEvent[]; prompts: SessionPrompt[]; cursor: SessionCursor | null; hasMore: boolean };
const noActivity: Activity = { events: [], prompts: [], cursor: null, hasMore: false };

function isBehind({ cursor, hasMore }: Activity, snapshot: SessionSnapshot) {
  return !cursor || hasMore || cursor.log_id !== snapshot.cursor.log_id
    || isNewerSequence(snapshot.cursor.after_seq, cursor.after_seq);
}

/** Events can be read past the snapshot's own high-water mark, so the page cursor extends it. */
function project(snapshot: SessionSnapshot, { events, cursor }: Activity) {
  const asOf = cursor && isNewerSequence(cursor.as_of_seq, snapshot.cursor.as_of_seq)
    ? cursor.as_of_seq : snapshot.cursor.as_of_seq;
  try {
    const base = { ...snapshot, cursor: { ...snapshot.cursor, as_of_seq: asOf } };
    const { session, approvals } = reduceSessionEvents(base, events);
    return { session, approvals, error: null };
  } catch (reason) {
    return { session: snapshot.session, approvals: snapshot.approvals, error: asError(reason, "Activity unavailable.") };
  }
}

function startsRun({ payload }: SessionEvent) {
  return payload.type === "session_created" || (payload.type === "state_changed" && payload.state === "starting");
}

/** Reads prompts until every run that these events start has its own, so both appear together. */
async function readPrompts(projectId: string, sessionId: string, known: SessionPrompt[], events: SessionEvent[]) {
  const prompts = [...known];
  const read = new Set(prompts.map((prompt) => prompt.operation_id));
  const missing = () => events.some((event) => startsRun(event) && event.operation_id && !read.has(event.operation_id));
  for (let hasMore = true; hasMore && missing();) {
    const page = await desktop.getSessionPrompts(projectId, sessionId, prompts.at(-1)?.operation_id ?? null, PAGE_SIZE);
    prompts.push(...page.prompts);
    page.prompts.forEach((prompt) => read.add(prompt.operation_id));
    hasMore = page.has_more;
  }
  return prompts;
}

/** Keeps a session's saved activity up to date, one page at a time. */
export function useSessionActivity(projectId: string, sessionId: string) {
  const snapshot = useQuery({
    queryKey: ["session-snapshot", projectId, sessionId],
    queryFn: () => desktop.getSessionSnapshot(projectId, sessionId),
  });
  const { data, refetch } = snapshot;
  const [activity, setActivity] = useState(noActivity);
  // A failed page is not requested again until the session changes or the user retries.
  const [failure, setFailure] = useState<{ error: Error; at: SessionSnapshot } | null>(null);
  const [loads, setLoads] = useState(0);
  const loading = useRef(false);
  const resets = useRef(0);
  const current = useMemo(() => data ? project(data, activity) : null, [data, activity]);
  const behind = !!data && isBehind(activity, data);
  const failed = !!failure && failure.at === data;

  useEffect(() => {
    if (!data || !behind || failed || loading.current) return;
    async function loadPage(from: SessionSnapshot) {
      try {
        const requested = activity.cursor ?? { ...from.cursor, after_seq: "0" };
        const page = await desktop.getSessionEvents(projectId, requested, PAGE_SIZE);
        // Asking again for a page that led nowhere would never end.
        if (!isNewerSequence(page.cursor.after_seq, requested.after_seq)
          && isBehind({ ...activity, cursor: page.cursor, hasMore: page.has_more }, from)) {
          throw new Error("Some activity could not be loaded.");
        }
        const prompts = await readPrompts(projectId, sessionId, activity.prompts, page.events);
        const known = new Set(activity.events.map((event) => event.id));
        resets.current = 0;
        setFailure(null);
        setActivity({
          events: [...activity.events, ...page.events.filter((event) => !known.has(event.id))],
          prompts, cursor: page.cursor, hasMore: page.has_more,
        });
      } catch (reason) {
        if (errorCode(reason) === "cursor_reset") {
          setActivity(noActivity);
          resets.current += 1;
          if (resets.current === 1) {
            await refetch();
            return;
          }
        }
        setFailure({ error: asError(reason, "Activity unavailable."), at: from });
      }
    }
    loading.current = true;
    void loadPage(data).finally(() => {
      loading.current = false;
      setLoads((count) => count + 1);
    });
  }, [projectId, sessionId, data, activity, behind, failed, loads, refetch]);

  function retry() {
    resets.current = 0;
    setFailure(null);
    if (current?.error) setActivity(noActivity);
    void refetch();
  }

  return {
    session: current?.session,
    approvals: current?.approvals ?? [],
    events: activity.events,
    prompts: activity.prompts,
    isLoading: snapshot.isPending || (behind && !failed),
    error: (failed ? failure.error : null) ?? snapshot.error ?? current?.error ?? null,
    refetch,
    retry,
  };
}
