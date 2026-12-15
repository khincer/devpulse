import { StartupSetting } from "../StartupSetting";
import { desktop } from "../desktop";
import type { Project } from "../desktop";
import { CodexConnectionSetting } from "./CodexConnectionSetting";
import { GlobalEnvironment } from "./GlobalEnvironment";
import { ToolchainView } from "./ToolchainView";

/** App-wide options. Nothing on this page belongs to a single project. */
export function SettingsView({ project }: { project?: Project }) {
  return (
    <>
      <header className="page-heading">
        <div className="heading-text">
          <p className="eyebrow">Devpulse</p>
          <h1>Settings</h1>
          <p>Options that apply to the whole app, not to one project.</p>
        </div>
      </header>
      <div className="settings-grid">
        <CodexConnectionSetting getState={desktop.getCodexConnection}
          connect={desktop.connectCodex} disconnect={desktop.disconnectCodex} />
        <section className="panel settings-startup" aria-labelledby="startup-heading">
          <div className="panel-heading">
            <div>
              <p className="eyebrow">System</p>
              <h2 id="startup-heading">Windows startup</h2>
            </div>
          </div>
          <StartupSetting getState={desktop.getStartupState} setEnabled={desktop.setStartupEnabled} />
        </section>
      </div>
      <GlobalEnvironment project={project} />
      <ToolchainView embedded />
    </>
  );
}
