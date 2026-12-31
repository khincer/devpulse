# Devpulse

Devpulse is a local-first Windows workbench for Git projects. Register a folder, grant trust when you want Devpulse to run Git there, and compare snapshots without leaving the desktop app.

## Run Devpulse

Use Windows with MSVC C++ Build Tools and WebView2, stable Rust, Node.js 24, pnpm 11.9.0, and Git on PATH.

```powershell
pnpm install --frozen-lockfile
cargo build --locked -p devpulse-desktop --bin devpulse-approvals --bin devpulse-simulated-provider
pnpm tauri dev
```

`pnpm tauri dev` builds only the desktop program. The `cargo build` line adds the two helper programs that simulated sessions need; run it again after changing them. Without them a simulated session fails to start, and the log names the missing program.

From the window, choose **Add folder** to register a Git worktree. Registration does not run Git. Grant trust only to folders whose code and configuration you trust, then capture a snapshot. Revoke trust to stop later captures without removing history.

If a project moves, open **Project settings** from Overview and use **Change folder**. Devpulse updates the registration without moving files or deleting notes and history. Trust the new folder separately before running project tools.

To stop tracking a project, open **Project settings** from Overview and use **Remove project**. After you confirm, Devpulse permanently deletes its saved history, notes, tasks, reminders and sessions. The folder and its files are not changed, and removal works even if the folder no longer exists. Any active session is stopped first.

Devpulse attempts a snapshot every five minutes for trusted projects, with backoff on failures. Git ahead and behind counts reflect local tracking refs; Devpulse does not fetch or treat a missing ref as zero drift. Closing the window leaves Devpulse in the system tray. Use **Show / Hide**, **Refresh All**, and **Quit** from the tray menu.

In the installed Windows app, turn on **Start with Windows** in the sidebar to open Devpulse in the tray when you sign in. The setting is off by default and applies only to your Windows account. Opening Devpulse yourself still shows the window.

## Tasks, reminders, and roadmap

Open a project's **Plan** tab to manage tasks and roadmap milestones. Tasks have a status, optional due date, optional milestone, and an optional reminder. Due dates do not schedule reminders automatically. Milestone progress counts completed linked tasks; milestone completion is manual.

Planning data stays in Devpulse's local database and follows the project when you use **Change folder**. Editing tasks does not require trusting the folder or run any project tools. Planning data is not exposed through MCP.

The global **Reminders** view keeps due reminders until you dismiss or snooze them. Completing or deleting a task cancels its reminder; reopening a completed task does not restore it. Closing the window leaves reminder processing running in the tray. **Quit** stops processing; reminders missed while the app is stopped or the PC is asleep appear after the next launch or resume. This version uses an in-app inbox, not Windows notifications, and does not wake the PC.

## Simulated coding sessions

Choose **New session** in a task in **Plan** or in **Sessions**, and enable simulated sessions separately from folder trust and agent sharing. Review the folder, task, tools and prompt before starting. A local simulator process then asks to edit an example file in a private folder that belongs to that run, and makes the edit only if you approve it. It changes no project files, contacts no AI provider, and consumes no AI credits. This consent covers the simulator only, never a real provider.

The project **Sessions** tab keeps local activity and separate session state/outcomes. Activity includes what the run says, its tool calls, usage and errors. The global **Approvals** inbox offers **Approve once** or **Deny** after refreshing the request. A request that nobody answers expires after 25 minutes and is denied. You can stop a session at any time, including while it is still starting. Task status and project health never change automatically from session outcomes. Changing folders or revoking consent blocks future actions; saved history remains local. To remove a session that has ended, choose **Delete session** in its menu; simulated sessions stay until you do. After a restart Devpulse starts nothing by itself: a session that was still active is shown as interrupted, and its open requests can't be approved anymore. **Quit** refuses while a session is active. Session contents are not shared over MCP.

Claude Code sessions are built but turned off in this version, and no setting turns them on. The rules for their history already apply: Devpulse removes a Claude session 30 days after its last activity, when it starts and once a day while it runs. It never removes one that may still be active. Deleting a session, or letting it expire, removes the conversation from Devpulse's history only. Claude Code keeps its own copy on the computer, and approved edits stay in the project.

History migration and standalone Tsukuru retirement remain later gated work.

## Git history and pull requests

Open **Git** to browse branch and merge history and see staged, unstaged, untracked, and conflicted paths. Remote-tracking branches reflect the refs already in your clone; Devpulse does not fetch.

For a trusted project with a GitHub.com `origin`, the same view lists open PRs, including drafts, using the existing `gh` sign-in. **Review required** reflects GitHub's review decision. **Your review requested** means GitHub directly requested a review from the signed-in user. Both can appear on the same PR. The local graph remains available if GitHub cannot be reached.

## Live GitHub Actions activity

In a trusted project with a GitHub.com `origin`, add `.devpulse/activity.json` to tell Devpulse which workflows represent pull-request CI and deployment. Devpulse reads GitHub Actions through the `gh` CLI's existing sign-in; it cannot start, retry, or cancel a run. Select an active Overview status to open that run in Deployments. Overview shows **Not configured** when the file or the GitHub.com `origin` is missing, and **Couldn't load** when a configured check fails.

```json
{
  "version": 1,
  "rules": [
    { "workflow_id": "12345678", "event": "pull_request", "role": "pr_ci" },
    {
      "workflow_id": "87654321",
      "event": "push",
      "role": "deployment",
      "job": "Rollout",
      "step": "Publish release",
      "branches": { "staging": "Staging", "main": "Main" }
    }
  ]
}
```

Use the numeric workflow ID, not the run ID or workflow name. Job and step names must match GitHub's display names exactly. Omit `step` if the whole job represents rollout. Devpulse does not treat deployment-status links as proof of the target environment: it uses the exact configured branch mapping, or shows the target as unavailable. Missing activity configuration does not affect saved deployments.

## Deployment history

Open **Deployments** to browse provider-reported deployments one local calendar day at a time. The list shows fetched history, not a complete provider audit. **Refresh** makes read-only requests for a trusted project using the installed CLI and its existing sign-in. Refresh errors do not remove saved history. Devpulse does not deploy, sign in, or run a repo-defined command.

| Provider | Project scope |
| --- | --- |
| GitHub | GitHub.com `origin`; deployment records in history, Actions runs in live activity |
| Vercel | Project linked through `.vercel/project.json`; Vercel CLI with the `api` command |
| Railway | Linked project, environment, and service; Railway CLI |
| AWS | The CloudFormation stacks and ECS services explicitly listed in `.devpulse/deployments.json` |

Example AWS configuration; omit the resource list you do not use:

```json
{
  "aws": {
    "profile": "dev",
    "region": "us-east-1",
    "cloudformation_stacks": ["my-stack"],
    "ecs_services": [{"cluster": "my-cluster", "service": "my-service"}]
  }
}
```

Use a profile with read-only access to the configured targets. Do not put tokens or keys in the project file.

Refreshes fetch recent history, not a complete archive. For CloudFormation, Devpulse reads the 50 most recent events per stack and lists stack-level transitions only; a busy update can fill that window with resource-level events.

## Local monitoring

In a trusted project, open **Monitoring**, enter the URL of your running app's local health endpoint, and choose **Save health check**. Devpulse creates or updates `.devpulse/monitors.json` without changing other checks. Edit the URL in Monitoring whenever it changes. This checks the local app only; it does not use Terraform configuration or a deployed endpoint.

To configure additional HTTP or process checks, edit `.devpulse/monitors.json` directly:

```json
{
  "checks": [
    {"name": "Local web", "kind": "http", "url": "http://127.0.0.1:3000/health"},
    {"name": "Local worker", "kind": "process", "executable": "worker.exe"}
  ]
}
```

Open **Monitoring** and choose **Check now** to test the configuration. Devpulse also checks trusted projects about once a minute while the desktop app runs, including when it is in the tray. Revoking trust prevents new checks; existing history remains visible.

Configure at most eight checks with distinct names in a manifest no larger than 16 KiB. HTTP checks use GET over plain HTTP against a literal loopback address, such as `127.0.0.1` or `[::1]`. Use an endpoint meant for health checks. Devpulse does not use proxies, follow redirects, or send credentials, and treats only 2xx responses as healthy. A connection failure or two-second timeout is unavailable, not an HTTP response. Process checks match an ASCII Windows `.exe` basename case-insensitively across the local machine. A match does not prove that this project launched the process. Devpulse never starts or stops it.

SQLite keeps the latest 500 observations per project: check name, type, status, time, and HTTP status and latency when available. Target URLs, executable names, response bodies, and process arguments are not recorded. Removing or editing a check does not erase its earlier results.

## Terraform configuration and preview

A registered project is a repository root, and its Terraform configuration can live anywhere below it. Open **Terraform** to see the resource, data source, and module declarations in a directory and their direct dependencies. Devpulse finds every directory with `.tf` or `.tf.json` files in a trusted project and lists its project-relative path. If it finds more than one, choose a **Module directory** to view its graph. The graph reads native `.tf` files; it reports JSON, override, and linked files but does not read them. Discovery and graphs only read files. They never run Terraform, read state, or contact providers, and they do not expand modules, resolve infrastructure instances, or show what is deployed.

The scan skips linked directories, generated folders such as `.terraform` and `node_modules`, and nested repositories: any folder below the project root with its own `.git`, which includes clones, submodules, and Git worktrees. To scan one of those, register it as its own project. A scan reads at most 32,768 directory entries and 32 levels of folders. Folders take turns, so one very large folder cannot hide configuration in the others. If a limit or an unreadable folder stops part of the scan, Devpulse says **Scan incomplete** and keeps what it found.

For trusted projects, **Overview** shows whether the project root has configuration, how many nested directories have some, whether the scan was incomplete, or that a complete scan found nothing. Devpulse checks when the project becomes trusted and then about every five minutes while the app runs, including in the tray. The check does not run Terraform or detect infrastructure drift, and finding a directory does not mean that it is initialized or deployed.

Install Terraform 1.1 or later, put its native executable on PATH, and initialize the directory you want to preview in your terminal. The project must be on a local Windows drive. Select a workspace and supply required variables through the normal Terraform configuration.

Then choose a **Working directory** under **Terraform → Preview directory** and select **Preview changes**. Devpulse saves this choice for each project and keeps it separate from the module you are browsing. If the project root has configuration, previews use the root until you choose another directory. Otherwise you must choose one: Devpulse never picks a nested directory for you. It checks the directory again before every preview. If the directory is missing, was replaced by a link, no longer has configuration, or has a full path longer than Windows can run Terraform in (about 258 characters), the preview does not run and Devpulse does not use another directory instead. The confirmation names the exact directory.

Devpulse asks for confirmation every time. Planning can run provider and data source code, contact configured services, and acquire a state lock. Use only projects and providers you trust. HCP Terraform and the legacy `remote` execution backend are not supported in Devpulse.

Devpulse uses the workspace selected on disk and ignores environment overrides for the workspace, data directory, CLI arguments, and diagnostic logging. It never runs init, applies changes, or saves a plan file. A preview is limited to one minute. If a preview times out, check whether the backend still holds a state lock before retrying.

History keeps the latest 100 previews per project: working directory, timestamps, outcome, and resource change counts only. Previews saved before directories could be chosen are marked, and always used the project root. Devpulse does not store diagnostics or state. Use your terminal to inspect detailed errors or changes; Terraform output there can contain sensitive information.

## Read project status from Codex or a Dot

Devpulse includes a Windows `devpulse-mcp.exe` helper beside the desktop executable. Register the helper at user scope in local Codex. Substitute the absolute path to your installed helper:

```powershell
codex mcp add devpulse -- "C:\path\to\devpulse-mcp.exe"
codex mcp get devpulse
```

In the project's **Overview**, open **Project settings** and turn on **Share status with agents**. Sharing is off by default and requires a trusted folder. The MCP can list shared projects and read their saved Git and monitor summaries and the latest in-memory Terraform check. Git and monitor observations are shared only if they were saved after the current opt-in; older history remains visible in Devpulse. Revoking trust or changing folders clears sharing. Tool calls do not run checks, expose project paths, or change project data. Turning sharing off blocks future reads, but does not retract responses an agent already received.

Use a fresh local Codex task, or ask your Dot to delegate to one on your connected Windows PC. Keep Devpulse and the Windows ChatGPT app running. No tunnel or API key is needed. The MCP is not directly callable from the Dot chat. To remove the user-level registration, run `codex mcp remove devpulse`.

For a scratch test, set `DEVPULSE_DATA_DIR` and the same random UUID in `DEVPULSE_AGENT_INSTANCE` for both the desktop and helper. Quit the normal desktop first, or use a test build with a different app identifier, so Devpulse's single-instance policy does not route the launch to the normal instance.

## File tree

```text
devpulse/
├── crates/
│   ├── devpulse-core/        # Domain, ports, trust gate, scheduler, and snapshot logic
│   └── devpulse-adapters/    # Git, local inspection, and SQLx SQLite implementations
│       └── migrations/      # Database schema and versioned changes
├── src/                    # React desktop workbench
│   ├── App.tsx              # Workspace shell and navigation
│   ├── views/               # One screen per file, with screen-specific tests
│   ├── desktop.ts           # Shared desktop API
│   └── bindings.ts          # Generated TypeScript commands and events
├── src-tauri/               # Tauri host and desktop configuration
│   ├── src/                 # IPC commands, tray, single instance, and refresh driver
│   └── capabilities/        # Webview permissions
├── .github/workflows/       # Windows build and test checks
├── docs/superpowers/plans/  # Phase scope and verification checklists
├── Cargo.toml               # Shared Rust workspace configuration
└── package.json             # Frontend tools and commands
```

The core does not import Tauri, SQLx, or Git process code. The native host manages one shared project service. It keeps the SQLite database and rolling logs under `%LOCALAPPDATA%\Devpulse\`; repository files are not used to store Devpulse state. SQLite retains the latest 100 snapshots per project. The environment view lists variable names and whether a value is present, never the value itself. The CLI inventory does not check provider authentication.

To test without touching your usual database, set `DEVPULSE_DATA_DIR` to an absolute scratch directory before launch.

## Verify

```powershell
pnpm typecheck
pnpm test
pnpm build
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
pnpm tauri build --debug --no-bundle
```

The debug desktop build produces `target/debug/devpulse-desktop.exe`. Regenerate `src/bindings.ts` after changing Rust IPC with `cargo run -p devpulse-desktop -- --export-bindings`. A Rust test checks that the repository bindings match the native command definitions.

To check a slow or failing simulated session by hand, start a debug build with an isolated `DEVPULSE_DATA_DIR` and set `DEVPULSE_SIMULATION_SCENARIO` to `hang_start`, `hang_launch`, `stall`, `duplicate_request`, `unconfirmed_answer`, `serving_lost`, `crash_while_waiting`, `helper_lost`, `malformed_request`, `oversized_request`, `shell_tool` or `talkative`.

## Build the Windows installer

From Windows x64 with the MSVC toolchain and the `x86_64-pc-windows-msvc` Rust target:

```powershell
pnpm install --frozen-lockfile
node ./node_modules/@tauri-apps/cli/tauri.js build --ci --target x86_64-pc-windows-msvc --bundles nsis --no-sign -- --locked
```

The unsigned per-user setup executable goes to `target/x86_64-pc-windows-msvc/release/bundle/nsis/` unless you set `CARGO_TARGET_DIR`. If WebView2 is missing, the installer needs internet access to download its bootstrapper. Use a disposable Windows VM for installation and upgrade checks. See the [Phase 5 verification checklist](docs/superpowers/plans/2026-12-02-windows-installers.md).

See the [foundation](docs/superpowers/plans/2026-11-27-foundation.md), [deployment history](docs/superpowers/plans/2026-11-28-deployment-history.md), [local monitoring](docs/superpowers/plans/2026-12-01-local-monitoring.md), and [Terraform preview](docs/superpowers/plans/2026-12-01-terraform-preview.md) plans.
