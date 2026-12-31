import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { useMutation, useQuery, useQueryClient, type QueryFilters } from "@tanstack/react-query";
import type { Project } from "./desktop";
import { desktop } from "./desktop";
import { appViews, NavigationDrawer, Sidebar, type AppView } from "./Sidebar";
import { ErrorNotice, Icon } from "./ui";
import { ApprovalInbox } from "./views/ApprovalInbox";
import { CodingSessions } from "./views/CodingSessions";
import { DeploymentTimeline } from "./views/DeploymentTimeline";
import { EnvironmentView } from "./views/EnvironmentView";
import { GitHistory } from "./views/GitHistory";
import { MonitorHistory } from "./views/MonitorHistory";
import { OpenPullRequests } from "./views/OpenPullRequests";
import { agentSharingKey } from "./views/ProjectAgentSharing";
import { ProjectOverview, snapshotsKey } from "./views/ProjectOverview";
import { ProjectPlan } from "./views/ProjectPlan";
import { planKey } from "./views/planView";
import { ProjectSettings } from "./views/ProjectSettings";
import { projectsKey } from "./views/projectAccess";
import { ReminderInbox, inboxKey } from "./views/ReminderInbox";
import { terraformCheckKey } from "./views/TerraformCheck";
import { TerraformHistory } from "./views/TerraformHistory";
import { TerraformTopology } from "./views/TerraformTopology";
import { terraformModulesKey, terraformTargetKey } from "./views/terraformDirectories";
import { SettingsView } from "./views/SettingsView";
import type { ActionsRunSelection } from "./views/actionsDiagram";

const views = [
  { id: "overview", title: "Overview" },
  { id: "plan", title: "Plan" },
  { id: "sessions", title: "Sessions" },
  { id: "git", title: "Git" },
  { id: "deployments", title: "Deployments" },
  { id: "monitoring", title: "Monitoring" },
  { id: "terraform", title: "Terraform" },
  { id: "environment", title: "Environment" },
] as const;
// App-wide views are reached from the sidebar rather than the project tabs.
// Project settings belongs to Overview, so it keeps the tabs but has none of its own.
type View = typeof views[number]["id"] | "project-settings" | AppView;

export function App() {
  const client = useQueryClient();
  const [view, setView] = useState<View>("overview");
  const [selectedId, setSelectedId] = useState("");
  const [selectedSessionId, setSelectedSessionId] = useState<string>();
  const [selectedTaskId, setSelectedTaskId] = useState<string>();
  const [addingTask, setAddingTask] = useState(false);
  const [runSelection, setRunSelection] = useState<ActionsRunSelection>();
  const [menuOpen, setMenuOpen] = useState(false);
  const menuToggle = useRef<HTMLButtonElement>(null);
  const workspace = useRef<HTMLElement>(null);
  const tabs = useRef<HTMLElement>(null);
  const projects = useQuery({ queryKey: projectsKey, queryFn: desktop.listProjects });
  const registration = useMutation({
    mutationFn: desktop.registerProject,
    onSuccess: (project) => {
      if (!project) return;
      client.setQueryData<Project[]>(projectsKey, (items) => [
        ...(items ?? []).filter((item) => item.id !== project.id),
        project,
      ]);
      setSelectedId(project.id);
      setRunSelection(undefined);
      setView("overview");
      void client.invalidateQueries({ queryKey: projectsKey });
    },
  });
  const relocation = useMutation({
    mutationFn: (project: Project) => desktop.relocateProject(project.id),
    onSuccess: async (next, previous) => {
      if (!next || next.root_path === previous.root_path) return;
      const checkFilter = { queryKey: terraformCheckKey(previous.id, previous.root_path), exact: true };
      const staleQueries: QueryFilters[] = [
        { queryKey: agentSharingKey(previous.id, previous.root_path), exact: true },
        { queryKey: ["project-activity", previous.id, previous.root_path], exact: true },
        { queryKey: ["environment", previous.id, previous.root_path], exact: true },
        { queryKey: ["actions-run", previous.id] },
        { queryKey: ["git-history", previous.id, previous.root_path], exact: true },
        { queryKey: ["git-changes", previous.id, previous.root_path], exact: true },
        { queryKey: ["open-pull-requests", previous.id, previous.root_path], exact: true },
        { queryKey: ["terraform-topology", previous.id, previous.root_path] },
        { queryKey: terraformModulesKey(previous), exact: true },
        { queryKey: terraformTargetKey(previous), exact: true },
      ];
      await Promise.all([
        client.cancelQueries({ queryKey: projectsKey, exact: true }),
        client.cancelQueries(checkFilter),
        ...staleQueries.map((filters) => client.cancelQueries(filters)),
      ]);
      setRunSelection((selection) => selection?.projectId === next.id ? undefined : selection);
      client.setQueryData<Project[]>(projectsKey, (items) =>
        items?.map((item) => item.id === next.id ? next : item),
      );
      client.setQueryData(checkFilter.queryKey, null);
      staleQueries.forEach((filters) => client.removeQueries(filters));
    },
  });
  const removal = useMutation({
    mutationFn: async (project: Project) => ({ project, removed: await desktop.removeProject(project.id) }),
    onSuccess: async ({ project, removed }) => {
      if (!removed) return;
      // Every project-scoped query keeps the project ID in the second key position.
      const owned: QueryFilters = { predicate: (query) => query.queryKey[1] === project.id };
      await Promise.all([
        client.cancelQueries({ queryKey: projectsKey, exact: true }),
        client.cancelQueries(owned),
      ]);
      setRunSelection((selection) => selection?.projectId === project.id ? undefined : selection);
      client.setQueryData<Project[]>(projectsKey, (items) => items?.filter((item) => item.id !== project.id));
      client.removeQueries(owned);
      void client.invalidateQueries({ queryKey: projectsKey });
      void client.invalidateQueries({ queryKey: inboxKey });
      void client.invalidateQueries({ queryKey: ["session-approvals"] });
      if (selected?.id === project.id) setView((current) => current === "project-settings" ? "overview" : current);
      document.getElementById("workspace")?.focus();
    },
  });
  const projectList = projects.data ?? [];
  const selected = projectList.find((project) => project.id === selectedId) ?? projectList[0];
  const appView = appViews.find((item) => item.id === view);

  // Runs before useEffect in the new view, so that view can still scroll to the item it was opened for.
  useLayoutEffect(() => { if (workspace.current) workspace.current.scrollTop = 0; }, [view, selected?.id]);
  useEffect(() => {
    tabs.current?.querySelector("[aria-current]")?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [view]);

  useEffect(() => {
    let dispose: (() => void) | undefined;
    let stopped = false;
    void desktop.onSnapshotCaptured((projectId) => {
      if (stopped) return;
      const filter = { queryKey: snapshotsKey(projectId), exact: true };
      // Invalidation alone can reuse an initial read started before the capture.
      void client.cancelQueries(filter).then(() => {
        if (!stopped) return client.invalidateQueries(filter);
      });
    }).then((unlisten) => {
      if (stopped) unlisten();
      else dispose = unlisten;
    }, () => undefined);
    return () => {
      stopped = true;
      dispose?.();
    };
  }, [client]);

  useEffect(() => {
    let stopped = false; let dispose: (() => void) | undefined;
    void desktop.onPlanningChanged((projectId) => {
      if (stopped) return;
      const filters: QueryFilters = projectId ? { queryKey: planKey(projectId) } : { queryKey: ["project-plan"] };
      void client.cancelQueries(filters).then(() => { if (!stopped) void client.invalidateQueries(filters); });
      const inboxFilter = { queryKey: inboxKey, exact: true };
      void client.cancelQueries(inboxFilter).then(() => {
        if (!stopped) void client.invalidateQueries(inboxFilter);
      });
    }).then((fn: () => void) => { if (stopped) fn(); else dispose = fn; }, () => undefined);
    return () => { stopped = true; dispose?.(); };
  }, [client]);

  useEffect(() => {
    let stopped = false; let dispose: (() => void) | undefined;
    void desktop.onSessionsChanged((projectId) => {
      if (stopped) return;
      const own = ["coding-sessions", "session-grant", "session-snapshot"].map((key) => projectId ? [key, projectId] : [key]);
      // One list has the approvals of every project.
      for (const queryKey of [...own, ["session-approvals"]]) {
        const filter = { queryKey };
        void client.cancelQueries(filter).then(() => { if (!stopped) void client.invalidateQueries(filter); });
      }
    }).then((fn: () => void) => { if (stopped) fn(); else dispose = fn; }, () => undefined);
    return () => { stopped = true; dispose?.(); };
  }, [client]);

  function closeMenu(focus: HTMLElement | null) {
    // The page behind a modal dialog cannot take focus until the dialog has closed.
    flushSync(() => setMenuOpen(false));
    focus?.focus();
  }
  function selectProject(project: Project) {
    if (selected?.id !== project.id) setRunSelection(undefined);
    setSelectedId(project.id);
    setSelectedTaskId(undefined);
    setSelectedSessionId(undefined);
    setAddingTask(false);
    if (view === "project-settings" || appView) setView("overview");
  }
  function selectAppView(next: AppView) {
    setRunSelection(undefined);
    setView(next);
  }
  function openSession(projectId: string, sessionId: string) {
    setSelectedId(projectId);
    setSelectedSessionId(sessionId);
    setView("sessions");
  }
  function openPlan(newTask: boolean) {
    setSelectedTaskId(undefined);
    setAddingTask(newTask);
    setView("plan");
  }
  function openTask(projectId: string, taskId: string) {
    setSelectedId(projectId);
    setSelectedTaskId(taskId);
    setAddingTask(false);
    setView("plan");
  }

  const navigation = {
    projects: projectList, isLoading: projects.isPending, isUnavailable: projects.isError,
    selectedId: selected?.id, view, isAdding: registration.isPending,
  };
  return (
    <>
      <a className="skip-link" href="#workspace">Skip to workspace</a>
      <div className="shell">
        <div className="compact-bar">
          <button type="button" className="button secondary" ref={menuToggle}
            aria-haspopup="dialog" aria-expanded={menuOpen} onClick={() => setMenuOpen(true)}>
            <Icon name="menu" />Menu
          </button>
          <strong>{appView?.title ?? selected?.name ?? "No project"}</strong>
        </div>
        <aside className="rail" aria-label="Workspace sidebar">
          <Sidebar {...navigation} onAddProject={() => registration.mutate()}
            onSelectProject={selectProject} onSelectView={selectAppView} />
        </aside>
        {menuOpen ? (
          <NavigationDrawer onDismiss={() => closeMenu(menuToggle.current)} onWiden={() => closeMenu(workspace.current)}>
            <Sidebar {...navigation}
              onAddProject={() => { closeMenu(menuToggle.current); registration.mutate(); }}
              onSelectProject={(project) => { closeMenu(workspace.current); selectProject(project); }}
              onSelectView={(next) => { closeMenu(workspace.current); selectAppView(next); }} />
          </NavigationDrawer>
        ) : null}
        <main id="workspace" className="workspace" tabIndex={-1} ref={workspace}>
          {!appView ? (
            <nav className="view-tabs" aria-label="Workspace sections" ref={tabs}>
              {views.map((item) => (
                <button type="button" className="view-tab"
                  onFocus={(event) => event.currentTarget.scrollIntoView?.({ block: "nearest", inline: "nearest" })}
                  aria-current={view === item.id ? "page"
                    : view === "project-settings" && item.id === "overview" ? "true" : undefined}
                  key={item.id} onClick={() => {
                    setRunSelection(undefined);
                    setSelectedTaskId(undefined);
                    setSelectedSessionId(undefined);
                    setAddingTask(false);
                    setView(item.id);
                  }}>
                  {item.title}
                </button>
              ))}
            </nav>
          ) : null}
          <div className="workspace-content">
            <ErrorNotice error={registration.error} />
            {view === "approvals" ? <ApprovalInbox onOpenSession={openSession} />
            : view === "reminders" ? <ReminderInbox onOpenTask={openTask} />
            : view === "settings" ? <SettingsView project={selected} /> : projects.isPending ? (
              <p className="section-note" role="status">Loading projects…</p>
            ) : projects.isError ? (
              <section className="welcome" aria-labelledby="registry-heading">
                <h1 id="registry-heading">Project registry</h1>
                <ErrorNotice error={projects.error} />
                <button type="button" className="button secondary" onClick={() => void projects.refetch()}>Retry projects</button>
              </section>
            ) : selected ? view === "sessions" ? (
              <CodingSessions projectId={selected.id} sessionId={selectedSessionId}
                onOpenPlan={() => openPlan(false)} />
            ) : view === "plan" ? (
              <ProjectPlan projectId={selected.id} selectedTaskId={selectedTaskId} startWithNewTask={addingTask}
                onOpenSession={(sessionId) => openSession(selected.id, sessionId)} />
            ) : view === "environment" ? (
              <EnvironmentView project={selected} key={selected.id} />
            ) : view === "deployments" ? (
              <DeploymentTimeline project={selected} key={selected.id}
                runSelection={runSelection} onDismissRun={() => setRunSelection(undefined)} />
            ) : view === "monitoring" ? (
              <MonitorHistory project={selected} key={selected.id} />
            ) : view === "git" ? (
              <>
                <header className="page-heading">
                  <div className="heading-text">
                    <h1>Git</h1>
                  </div>
                </header>
                <GitHistory project={selected} getHistory={desktop.getGitHistory} getChanges={desktop.getGitChanges}
                  getActivity={desktop.getGitCommitActivity}>
                  {(ids, selectCommit) => <OpenPullRequests project={selected} load={desktop.listOpenPullRequests}
                    open={desktop.openPullRequest} visibleCommitIds={ids} onSelectCommit={selectCommit} />}
                </GitHistory>
              </>
            ) : view === "terraform" ? (
              <TerraformHistory project={selected} key={selected.id}>
                <TerraformTopology key={selected.root_path} project={selected}
                  discoverModules={desktop.listTerraformModules} loadTopology={desktop.getTerraformTopology} />
              </TerraformHistory>
            ) : view === "project-settings" ? (
              <ProjectSettings project={selected} key={selected.id}
                onBack={() => {
                  setView("overview");
                  document.getElementById("workspace")?.focus();
                }}
                onChangeFolder={() => relocation.mutate(selected)}
                isChangingFolder={relocation.isPending}
                folderChangeError={relocation.variables?.id === selected.id ? relocation.error : null}
                onRemove={() => removal.mutate(selected)}
                isRemoving={removal.isPending}
                removeError={removal.variables?.id === selected.id ? removal.error : null} />
            ) : <ProjectOverview project={selected} key={selected.id}
              onOpenPlan={() => openPlan(false)}
              onAddTask={() => openPlan(true)}
              onOpenSettings={() => setView("project-settings")}
              isChangingFolder={relocation.isPending}
              isRemoving={removal.isPending}
              onOpenRun={(selection) => {
                setSelectedId(selection.projectId);
                setRunSelection(selection);
                setView("deployments");
              }} /> : (
              <section className="welcome" aria-labelledby="welcome-heading">
                <h1 id="welcome-heading">Register a project folder</h1>
                <p>{view === "deployments"
                  ? "Choose a local project folder before importing its deployment history."
                  : view === "monitoring" ? "Choose a local project folder to view its HTTP and process checks."
                  : view === "terraform" ? "Choose a local project folder to inspect Terraform configuration and preview changes."
                  : view === "git" ? "Choose a local project folder to view Git history and open pull requests."
                  : "Choose a local folder to track Git status and inspect environment keys. Registering it does not run Git."}</p>
                <button type="button" className="button primary" disabled={registration.isPending}
                  onClick={() => registration.mutate()}>
                  <Icon name="add" size={19} />{registration.isPending ? "Opening folder picker…" : "Choose project folder"}
                </button>
              </section>
            )}
          </div>
        </main>
      </div>
    </>
  );
}
