import { useEffect, useRef, type ReactNode } from "react";
import type { Project } from "./desktop";
import { displayPath, Icon } from "./ui";

/** Views that belong to the whole app rather than to one project. */
export const appViews = [
  { id: "approvals", title: "Approvals", icon: "lock" },
  { id: "reminders", title: "Reminders", icon: "clock" },
  { id: "settings", title: "Settings", icon: "settings" },
] as const;
export type AppView = typeof appViews[number]["id"];

type SidebarProps = {
  projects: Project[];
  isLoading: boolean;
  isUnavailable: boolean;
  selectedId?: string;
  view: string;
  isAdding: boolean;
  onAddProject: () => void;
  onSelectProject: (project: Project) => void;
  onSelectView: (view: AppView) => void;
};

/** Shown beside the workspace in wide windows, and inside NavigationDrawer in narrow ones. */
export function Sidebar(props: SidebarProps) {
  const { projects, selectedId, view } = props;
  return (
    <>
      <div className="brand"><Icon name="pulse" size={20} /><span>Devpulse</span></div>
      <nav className="project-nav" aria-label="Local projects">
        <div className="rail-title">
          <p>Projects</p>
          <button className="add-icon" type="button" title="Add project" aria-label="Add project"
            disabled={props.isAdding} onClick={props.onAddProject}>
            <Icon name="add" size={18} />
          </button>
        </div>
        {projects.length ? (
          <ul>{projects.map((project) => (
            <li key={project.id}>
              <button type="button" className="rail-action"
                aria-current={project.id === selectedId ? "true" : undefined}
                onClick={() => props.onSelectProject(project)}
                title={displayPath(project.root_path)}>
                <Icon name="folder" size={17} />
                <span>{project.name}</span>
                {!project.trusted ? <Icon name="lock" size={14} /> : null}
              </button>
            </li>
          ))}</ul>
        ) : <p className="rail-empty">{props.isLoading ? "Loading projects…"
          : props.isUnavailable ? "Folders could not be loaded." : "No folders registered."}</p>}
      </nav>
      <div className="rail-footer">
        {appViews.map((item) => (
          <button key={item.id} type="button" className="rail-action"
            aria-current={view === item.id ? "page" : undefined}
            onClick={() => props.onSelectView(item.id)}>
            <Icon name={item.icon} size={17} />{item.title}
          </button>
        ))}
      </div>
    </>
  );
}

/** Matches the width in styles.css at which the persistent sidebar returns. */
const WIDE_WINDOW = "(min-width: 900px)";

export function NavigationDrawer({ onDismiss, onWiden, children }: {
  onDismiss: () => void;
  onWiden: () => void;
  children: ReactNode;
}) {
  const node = useRef<HTMLDialogElement>(null);
  const widened = useRef(onWiden);
  useEffect(() => { widened.current = onWiden; });
  useEffect(() => {
    const dialog = node.current;
    dialog?.showModal();
    const wide = window.matchMedia?.(WIDE_WINDOW);
    const close = (event: MediaQueryListEvent) => { if (event.matches) widened.current(); };
    wide?.addEventListener("change", close);
    return () => {
      wide?.removeEventListener("change", close);
      if (dialog?.open) dialog.close?.();
    };
  }, []);
  return (
    <dialog ref={node} className="navigation-drawer" aria-label="Navigation"
      onCancel={(event) => { event.preventDefault(); onDismiss(); }}
      onClick={(event) => { if (event.target === event.currentTarget) onDismiss(); }}>
      <div className="rail">
        <button type="button" className="add-icon drawer-close" aria-label="Close navigation" autoFocus onClick={onDismiss}>
          <Icon name="close" size={18} />
        </button>
        {children}
      </div>
    </dialog>
  );
}
