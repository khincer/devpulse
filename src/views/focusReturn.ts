import { useEffect, useRef, type RefObject } from "react";

/**
 * Restores focus lost while controls were disabled; falls back when the control is gone or stays disabled.
 * Focus that the user has moved to another usable control stays there.
 */
export function useFocusReturn(busy: boolean, fallback: RefObject<HTMLElement | null>) {
  const target = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (busy || !target.current) return;
    const control = target.current;
    target.current = null;
    const active = document.activeElement;
    if (active && active !== document.body && active !== control && !active.matches(":disabled")) return;
    if (control.isConnected && !control.matches(":disabled")) control.focus();
    else fallback.current?.focus();
  }, [busy, fallback]);
  return (control: HTMLElement | null) => { target.current = control; };
}
