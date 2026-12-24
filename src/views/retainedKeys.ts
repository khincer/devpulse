import { useRef } from "react";
import { errorCode } from "../desktopError";

/**
 * Idempotency keys that survive a lost response, so retrying the same request replays it.
 * A conflict retires the key: the backend never re-runs an operation whose outcome is unknown.
 */
export function useRetainedKeys() {
  const keys = useRef(new Map<string, string>());
  return {
    keyFor(request: string) {
      const key = keys.current.get(request) ?? crypto.randomUUID();
      keys.current.set(request, key);
      return key;
    },
    succeeded(request: string) {
      keys.current.delete(request);
    },
    failed(request: string, error: unknown) {
      if (errorCode(error) === "conflict") keys.current.delete(request);
    },
    forget(request: string) {
      keys.current.delete(request);
    },
    clear() {
      keys.current.clear();
    },
  };
}
