import { useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import "./ActionMenu.css";

export type MenuItem = {
  label: string;
  /** Set on every item to make the menu a single choice. */
  checked?: boolean;
  danger?: boolean;
  /** Runs after the menu closes, with focus already back on the trigger. */
  onSelect: (trigger: HTMLButtonElement) => void;
};

export function MoreIcon() {
  return (
    <svg aria-hidden="true" viewBox="0 0 16 16" width="16" height="16" fill="currentColor">
      <circle cx="3" cy="8" r="1.4" /><circle cx="8" cy="8" r="1.4" /><circle cx="13" cy="8" r="1.4" />
    </svg>
  );
}

/** Menu button. Moving through the items never selects one. */
export function ActionMenu({ label, items, className, disabled, children }: {
  label: string;
  items: MenuItem[];
  className?: string;
  disabled?: boolean;
  children: ReactNode;
}) {
  const id = useId();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const options = () => [...menu.current?.querySelectorAll<HTMLButtonElement>("button") ?? []];

  useEffect(() => {
    const element = menu.current;
    if (!open || !element) return;
    // The top layer keeps the menu from being clipped by the page or the details panel.
    if (typeof element.showPopover === "function") {
      element.popover = "manual";
      element.showPopover({ source: trigger.current ?? undefined });
    }
    (element.querySelector<HTMLElement>("[aria-checked=true]") ?? element.querySelector("button"))?.focus();
  }, [open]);

  function close() {
    trigger.current?.focus();
    setOpen(false);
  }
  function onKeyDown(event: KeyboardEvent) {
    const all = options();
    const index = all.indexOf(document.activeElement as HTMLButtonElement);
    let next: HTMLButtonElement | undefined;
    if (event.key === "ArrowDown") next = all[(index + 1) % all.length];
    else if (event.key === "ArrowUp") next = all[(index <= 0 ? all.length : index) - 1];
    else if (event.key === "Home") next = all[0];
    else if (event.key === "End") next = all[all.length - 1];
    else if (event.key === "Escape") {
      // Handled here so the same press does not also close a surrounding dialog.
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    } else if (event.key === "Tab") {
      close();
      return;
    } else if (/^\S$/.test(event.key) && !event.ctrlKey && !event.metaKey && !event.altKey) {
      next = [...all.slice(index + 1), ...all.slice(0, index + 1)]
        .find((item) => item.textContent?.toLowerCase().startsWith(event.key.toLowerCase()));
    } else return;
    event.preventDefault();
    next?.focus();
  }

  return (
    <div className="action-menu">
      <button type="button" ref={trigger} className={className} aria-label={label} aria-haspopup="menu"
        aria-expanded={open} aria-controls={open ? id : undefined} disabled={disabled}
        onClick={() => setOpen((current) => !current)}
        onKeyDown={(event) => {
          if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
          event.preventDefault();
          setOpen(true);
        }}>{children}</button>
      {open ? (
        <div ref={menu} id={id} role="menu" aria-label={label} tabIndex={-1} className="action-menu-list"
          onKeyDown={onKeyDown}
          onBlur={(event) => {
            // The trigger toggles on click, so moving to it must not close the menu first.
            const next = event.relatedTarget;
            if (next !== trigger.current && !event.currentTarget.contains(next)) setOpen(false);
          }}>
          {items.map((item) => (
            <button type="button" key={item.label} tabIndex={-1} data-danger={item.danger || undefined}
              role={item.checked === undefined ? "menuitem" : "menuitemradio"} aria-checked={item.checked}
              onClick={() => {
                close();
                if (trigger.current) item.onSelect(trigger.current);
              }}>{item.label}</button>
          ))}
        </div>
      ) : null}
    </div>
  );
}
