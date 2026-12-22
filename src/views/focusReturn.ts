import { useEffect, useRef, type RefObject } from "react";

/** Restores focus lost while controls were disabled; falls back when the control is gone or stays disabled. */
export function useFocusReturn(busy: boolean, fallback: RefObject<HTMLElement | null>) {
  const target = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (busy || !target.current) return;
    const control = target.current;
    target.current = null;
    if (control.isConnected && !control.matches(":disabled")) control.focus();
    else fallback.current?.focus();
  }, [busy, fallback]);
  return (control: HTMLElement | null) => { target.current = control; };
}
