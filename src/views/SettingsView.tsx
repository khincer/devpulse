import { useId, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { StartupSetting } from "../StartupSetting";
import { desktop } from "../desktop";
import type { Project } from "../desktop";
import { Icon } from "../ui";
import { CodexConnectionSetting } from "./CodexConnectionSetting";
import { GlobalEnvironment } from "./GlobalEnvironment";
import { ToolchainView } from "./ToolchainView";

const tabs = [
  { id: "general", label: "General", icon: "settings" },
  { id: "agents", label: "Agents", icon: "plug" },
  { id: "toolchain", label: "Toolchain", icon: "toolchain" },
  { id: "environment", label: "Environment", icon: "environment" },
] as const;

type TabId = typeof tabs[number]["id"];

/** App-wide options. Nothing on this page belongs to a single project. */
export function SettingsView({ project }: { project?: Project }) {
  const [active, setActive] = useState<TabId>("general");
  const idPrefix = useId();
  const buttons = useRef<Record<string, HTMLButtonElement | null>>({});

  function move(event: KeyboardEvent<HTMLDivElement>) {
    const index = tabs.findIndex((tab) => tab.id === active);
    const next = event.key === "ArrowRight" ? (index + 1) % tabs.length
      : event.key === "ArrowLeft" ? (index - 1 + tabs.length) % tabs.length
      : event.key === "Home" ? 0
      : event.key === "End" ? tabs.length - 1
      : undefined;
    if (next === undefined) return;
    event.preventDefault();
    setActive(tabs[next].id);
    buttons.current[tabs[next].id]?.focus();
  }

  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <p className="eyebrow">Devpulse</p>
          <h1>Settings</h1>
          <p>Options that apply to the whole app, not to one project.</p>
        </div>
      </header>
      <div className="settings-tabs" role="tablist" aria-label="Settings sections" onKeyDown={move}>
        {tabs.map((tab) => (
          <button key={tab.id} type="button" role="tab" id={`${idPrefix}-${tab.id}`}
            ref={(element) => { buttons.current[tab.id] = element; }}
            aria-selected={tab.id === active} aria-controls={`${idPrefix}-panel`}
            tabIndex={tab.id === active ? 0 : -1} onClick={() => setActive(tab.id)}>
            <Icon name={tab.icon} size={16} />{tab.label}
          </button>
        ))}
      </div>
      <div role="tabpanel" id={`${idPrefix}-panel`} aria-labelledby={`${idPrefix}-${active}`} className="settings-panel">
        {active === "general" ? (
          <section className="panel settings-startup" aria-labelledby="startup-heading">
            <div className="panel-heading">
              <div>
                <p className="eyebrow">System</p>
                <h2 id="startup-heading">Windows startup</h2>
              </div>
            </div>
            <StartupSetting getState={desktop.getStartupState} setEnabled={desktop.setStartupEnabled} />
          </section>
        ) : null}
        {active === "agents" ? (
          <CodexConnectionSetting getState={desktop.getCodexConnection}
            connect={desktop.connectCodex} disconnect={desktop.disconnectCodex} />
        ) : null}
        {active === "toolchain" ? <ToolchainView /> : null}
        {active === "environment" ? <GlobalEnvironment project={project} /> : null}
      </div>
    </>
  );
}
