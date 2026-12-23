import type { Project } from "../desktop";
import { Icon } from "../ui";
import { useAgentSharing } from "./ProjectAgentSharing";

/** Trust and sharing at a glance. The controls live in project settings. */
export function ProjectAccessStatus({ project, onManage }: { project: Project; onManage: () => void }) {
  const sharing = useAgentSharing(project);
  // Revoking trust clears sharing, so an untrusted project is never shared.
  const shared = !project.trusted ? "off"
    : sharing.isError ? "unavailable"
    : sharing.isPending ? "checking…"
    : sharing.data ? "on" : "off";
  return (
    <section className="panel access-status" aria-label="Project access">
      <ul>
        <li><Icon name="lock" size={15} />{project.trusted ? "Trusted" : "Not trusted"}</li>
        <li><Icon name="plug" size={15} />{`Agent sharing ${shared}`}</li>
      </ul>
      <button type="button" className="text-button" aria-label="Manage access" onClick={onManage}>Manage</button>
    </section>
  );
}
