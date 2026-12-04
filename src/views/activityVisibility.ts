import { useSyncExternalStore } from "react";

const isVisible = () => document.visibilityState === "visible";
const listenToVisibility = (notify: () => void) => {
  document.addEventListener("visibilitychange", notify);
  return () => document.removeEventListener("visibilitychange", notify);
};

export function useActivityVisibility(): boolean {
  return useSyncExternalStore(listenToVisibility, isVisible);
}

export const activityPollInterval = 60_000;
