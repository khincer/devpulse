# Delivery Overview Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Show live delivery activity, browse one day of deployment history, and improve the local workspace with Notes, collapsible Environment sections, and optional Windows startup.

**Architecture:** Keep GitHub reads in the trusted Rust adapter path and keep activity separate from the cached provider deployment feed. React owns navigation, calendar pagination, and rendering; SQLite owns project Notes; Windows owns the sign-in registration.

**Tech Stack:** Rust, Tauri/Specta, SQLite/SQLx, React Query, Vitest, Mermaid, NSIS.

**Spec:** [Delivery activity and desktop overview](../specs/2026-12-02-delivery-overview-design.md)

## Global Constraints

- Preserve the existing `src/views/` move and other working-tree changes. Do not stage unrelated files or enable receipt-driven review. Implement the tracks separately: history can ship without live activity, and neither depends on the workspace controls or startup.
- GitHub activity is read-only and trusted-project-only. Reuse the CLI session; never expose raw GitHub responses, logs, credentials, or workflow actions. No cloud status inference.
- Keep existing deployment retention and migration bytes. Notes are local plain text, with a 2,000-character limit. Activity polls every minute only while Overview or run detail is visible. History shows 25 rows per page within one local calendar date.
- Windows startup is off unless the user enables it, is current-user only, and never registers a dev or portable build. No host installation or real registry changes during automated tests.
- Use generated `src/bindings.ts` for new IPC. Where a task touches IPC, run `cargo run -p devpulse-desktop -- --export-bindings` and `cargo test --locked -p devpulse-desktop --test bindings` before frontend verification.

## Review Focus

1. A bounded GitHub result can be incomplete even when the request succeeds; it must not produce Idle (Task 2).
2. A newer attempt may reuse a run ID; jobs from the previous attempt must not drive the current status (Task 2).
3. Switching projects while a request is pending must not show the old project's run or note (Tasks 3 and 4).
4. An open app can cross local midnight or a DST boundary without reloading (Task 1).
5. A startup launch arriving after a manual launch must not bring the existing window forward (Task 6).

## Track A — Daily deployment history

### Task 1: Calendar and row pagination

**Files:** Create `src/views/deploymentHistory.ts` and `src/views/deploymentHistory.test.ts`; modify `src/views/DeploymentTimeline.tsx`, `src/views/DeploymentTimeline.test.tsx`, and `src/styles.css`.

**Interfaces:** `localDayKey(date: Date): string` returns a local `YYYY-MM-DD`. `shiftLocalDay(day: string, offset: number): string` moves by calendar date. `pageDeployments(records: readonly DeploymentRecord[], day: string, matches: (record: DeploymentRecord) => boolean, page: number): { rows: DeploymentRecord[]; page: number; pageCount: number }` uses zero-based pages, returns page 0/count 0 when empty, and clamps out-of-range requests.

- [ ] **Test:** `pages only provider deployments on the selected local day` asserts a same-day GitHub `run:1` is excluded, `deployment:1` and a non-GitHub provider record remain, neither adjoining midnight leaks in, filters apply before pagination, and 26 matching rows produce pages of 25 and 1 with stable `(occurred_at DESC, provider ASC, external_id ASC)` ordering. `keeps the selected day across DST` checks New York's 23- and 25-hour days. `follows today across midnight until a day is selected` proves Today resumes the moving default, while a manually selected date stays fixed. Verify resets on navigation/filter changes and that filtered/empty pages show a useful message.
- [ ] **Red:** Run `pnpm test src/views/deploymentHistory.test.ts src/views/DeploymentTimeline.test.tsx`; expect the new helper or controls to be missing.
- [ ] **Implement:** Derive an inclusive local midnight and exclusive next local midnight via calendar arithmetic, not 24-hour addition or UTC parsing of the date key. Read the existing cached list; exclude `provider === "gh"` unless its external ID starts with `deployment:`. Add Previous day, Next day, Today, and separate row paging. Disable Next day at today. In Today mode, reschedule a local-midnight timer and recompute on focus; clean up listeners/timer. Label results as fetched history, not exhaustive. Keep cached `run:` records untouched.
- [ ] **Green:** Rerun the targeted tests, then run `pnpm typecheck`; expect zero failures. Keep this as a history-only work unit.

## Track B — Live GitHub Actions status

### Task 2: Trusted activity model and read-only IPC

**Files:** Create `crates/devpulse-core/src/activity.rs`, `crates/devpulse-core/tests/activity.rs`, `crates/devpulse-adapters/src/github_activity.rs`, and `crates/devpulse-adapters/src/github_activity_tests.rs`; modify the core and adapter `lib.rs` files, `crates/devpulse-adapters/src/deployment_github.rs`, `src-tauri/src/{commands,lib,runtime}.rs`, `src-tauri/tests/bindings.rs`, `src/{bindings,desktop}.ts`, and `README.md`.

**Interfaces:** `classify_activity(rules: &[ActivityRule], evidence: &[RunEvidence]) -> ActivityStatus` returns a tagged `idle | pr_ci | deployment_ci | deploying | unavailable` status. Active variants carry an `ActionsRunRef { run_id: String, attempt: u32, workflow_name: String, pr_number: Option<u32> }`; deploying also carries `target: Option<String>` and `step: Option<String>`. `ActivitySnapshot { status: ActivityStatus, checked_at: DateTime<Utc> }` timestamps the observation. `ActionsRunDetail` carries the same run ref plus `jobs: Vec<ActionsJob>`; each job carries `name`, `status`, and ordered `steps: Vec<ActionsStep>` with `number`, `name`, and `status`. Expose `desktop.getProjectActivity(projectId)` and `desktop.getActionsRunDetail(projectId, runId, attempt)` through `get_project_activity` and `get_actions_run_detail`; never accept repo, URLs, commands, or paths over IPC.

- [ ] **Test:** `uses_workflow_id_and_event` classifies a `pull_request` on `main` as PR CI, not a deployment. `ranks_observed_rollout_and_reports_conflicts` asserts rollout beats deployment CI beats PR CI for complete observations, newer runs win ties, and conflicting targets return `None`. Cover queued and pre-rollout deployment CI, actual rollout with missing visible step, no active mapped runs, missing or malformed config, duplicate rules, missing job evidence, order of steps, truncated results, revoked trust, and two attempts with conflicting statuses. An attempt-specific detail request for attempt 2 must never display jobs from attempt 1.
- [ ] **Red:** Run `cargo test -p devpulse-core --test activity` and `cargo test -p devpulse-adapters github_activity`; expect absent activity contracts/tests or failing fixture assertions.
- [ ] **Implement core:** Parse `.devpulse/activity.json` v1 as `{version:1,rules:[...]}`. Rule fields: `workflow_id` (positive decimal string), `event` (exact GitHub event), `role` (`pr_ci` or `deployment`), and for deployment `job`, optional `step`, and optional `environments` and `branches` maps from exact names to display targets. Reject unknown fields, empty strings, duplicate workflow/event pairs, PR rules with rollout fields, more than 20 rules, strings over 128 characters, and manifests over 32 KiB. Match job and step by exact name; ambiguous or incomplete evidence is unavailable. If there is no positive evidence for a verified environment, use the configured exact branch mapping; do not treat matching SHA alone as proof of the run and rollout. Never infer a target from the branch name alone. Document one PR and one deployment rule in the README.
- [ ] **Implement adapter:** Reuse the existing GitHub origin validator, read-only `gh api` wrapper and confined file opening. Validate the `.devpulse` parent and file against traversal/reparse points. Use GitHub workflow runs and attempt-specific jobs APIs, only sanitized metadata, and string IDs across IPC. Bound each refresh to 12 GETs, 25 seconds, and 100 entries per page; follow pagination only inside those bounds. Report incomplete coverage as unavailable rather than returning false Idle. A request for run detail revalidates the project's origin and trust and confirms the run belongs to the repo and matches a configured workflow/event. No extra GitHub query for a run label or URL supplied by the UI.
- [ ] **Implement IPC and verify:** Reuse `AppState::project`, the trusted gate, and generated commands. Add a per-project lock or shared request keyed by project UUID to prevent competing activity reads; recheck trust after acquiring the gate and before returning a remote result. Rerun both targeted Rust suites and the bindings check; expect success. Keep fixture data offline.

### Task 3: Overview status and exact-run Mermaid detail

**Files:** Create `src/views/DeliveryStatus.tsx`, `src/views/ActionsRunDetail.tsx`, `src/views/actionsDiagram.ts`, and `src/views/ActionsRunDetail.test.tsx`; modify `src/App.tsx`, `src/App.test.tsx`, `src/views/{ProjectOverview,DeploymentTimeline}.tsx`, `src/styles.css`, `package.json`, and `pnpm-lock.yaml`.

**Interfaces:** `ActionsRunSelection = { projectId: string; runId: string; attempt: number }`; `DeliveryStatus` receives `project` and `onOpenRun(selection)`. `DeploymentTimeline` takes optional `runSelection`. `buildActionsDiagram(detail: ActionsRunDetail): string` builds code-generated Mermaid only, not user-authored markup.

- [ ] **Test:** `opens the precise run independently of history day` clicks a staging deploy with an active step and asserts detail shows the supplied project/run/attempt even though a different day is on screen. Check focus moves to detail, switching projects while the first result is pending renders no old result, unmatched/untrusted projects do not poll, hiding the window stops polling, showing it refreshes, and failed refresh says unavailable with last-good time rather than Idle. Test multiple active labels, unknown target/step copy, step order, malicious labels as literal text, no cross-job edges, and a failed graph leaving the complete list usable.
- [ ] **Red:** Run `pnpm test src/App.test.tsx src/views/ActionsRunDetail.test.tsx`; expect missing status navigation, renderer, or tests to fail.
- [ ] **Implement:** Store selection in the shell, clear on project change or manual navigation away, and key queries by project and run attempt. Poll every 60,000 ms while mounted and visible; observe actual WebView visibility on minimize and tray hide. If `visibilitychange` is insufficient on Windows, extend `src-tauri/src/tray.rs`, `src-tauri/src/lib.rs`, and `src/desktop.ts` with an explicit main-window visibility event and regenerate bindings. Show “Idle” only after a successful current response; keep the last successful timestamp on refresh failure. Lazy-load a pinned local Mermaid build with strict security, no HTML labels, no click actions, and no `bindFunctions`. Use generated labels like “Job 1” and “Step 1.2” with the real labels in the adjacent visible text list; use the same numbering in both and mark the active step in both. Generate edges only for steps within each observed job. Verify the shipped CSP still works without loosening it.
- [ ] **Green:** Rerun targeted suites, `pnpm typecheck`, and `pnpm build`; verify graph rendering and tray pause in the packaged Windows WebView, not only a mocked renderer. Keep live detail independent of Task 1's date/page state.

## Track C — Local workspace controls

### Task 4: Editable per-project Notes

**Files:** Create `crates/devpulse-adapters/migrations/0006_project_notes.sql`, `crates/devpulse-adapters/tests/project_notes.rs`, `src/views/ProjectNotes.tsx`, and `src/views/ProjectNotes.test.tsx`; modify `crates/devpulse-adapters/src/sqlite.rs`, `src-tauri/src/{commands,lib}.rs`, `src-tauri/tests/bindings.rs`, `src/{desktop,bindings}.ts`, `src/views/ProjectOverview.tsx`, and `src/styles.css`.

**Interfaces:** `SqliteProjectRepository::get_project_note(project_id: Uuid) -> Result<Option<String>, CoreError>` and `save_project_note(project_id: Uuid, text: &str) -> Result<Option<String>, CoreError>`; desktop exposes the corresponding camel-case methods. `None` means no note.

- [ ] **Test:** Persist plain text across a reopened SQLite connection, keep a second project empty, reject unknown project IDs, accept 2,000 Unicode scalar values and reject 2,001, and clear the note on Save of all whitespace. In the UI check empty state, Cancel preserving saved data, Save failure preserving the draft, and changing projects during Save without cross-project cache writes.
- [ ] **Red:** Run `cargo test -p devpulse-adapters --test project_notes` and `pnpm test src/views/ProjectNotes.test.tsx`; expect missing contracts or failing tests.
- [ ] **Implement:** Add a project FK with `ON DELETE CASCADE` and use the repository's SQLite pool. Validate length at IPC/storage independently from frontend; count with `.chars().count()` in Rust and `Array.from(text).length` in JS, not UTF-16 `maxLength`. Use a project-scoped query key and update only the mutation's originating key. No trust requirement for local user-authored notes; render text without HTML, uploads, or project-file writes.
- [ ] **Green:** Regenerate bindings, rerun the Rust/TypeScript tests, and run `pnpm typecheck`; expect success.

### Task 5: Independent Environment disclosure

**Files:** Modify `src/views/EnvironmentView.tsx` and `src/styles.css`; create `src/views/EnvironmentView.test.tsx`.

**Interfaces:** Keep `EnvironmentView({ project }: { project: Project })` and the existing inspect/rescan IPC unchanged.

- [ ] **Test:** Close each group by keyboard; verify the other group's state is unchanged, closed content is not visible, Rescan keys remains usable, and the response contains only names and Set/Empty indicators. Rescanning must not reopen the groups.
- [ ] **Red:** Run `pnpm test src/views/EnvironmentView.test.tsx`; expect missing disclosure controls.
- [ ] **Implement:** Use native `details`/`summary` for Project .env files and OS environment names, initially open to preserve today's discoverability. Keep Rescan outside both and preserve the values-omitted copy.
- [ ] **Green:** Rerun the targeted test and `pnpm typecheck`; expect success.

### Task 6: Optional Windows sign-in startup

**Files:** Create `src-tauri/src/startup.rs`, `src-tauri/tests/startup_policy.rs`, `src/StartupSetting.tsx`, and `src/StartupSetting.test.tsx`; modify `src-tauri/src/{main,lib,commands}.rs`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `Cargo.lock`, `src-tauri/tests/bindings.rs`, `src/App.tsx`, `src/desktop.ts`, `src/bindings.ts`, and `README.md`.

**Interfaces:** `StartupState { available: bool, enabled: bool }`; `desktop.getStartupState()` and `desktop.setStartupEnabled(enabled: boolean)` obtain the OS state through narrow Rust commands. `--startup` requests a hidden first window and does not activate an existing instance.

- [ ] **Test:** With injected installation evidence and a fake OS registration adapter, assert default off, enable/disable round trips, errors preserve the last verified state, executable mismatch forbids registration, and duplicate startup does not show the existing window. Test the UI's disabled/unavailable and failed-toggle states. Keep `--export-bindings` functioning in debug.
- [ ] **Red:** Run `cargo test -p devpulse-desktop --test startup_policy` and `pnpm test src/StartupSetting.test.tsx`; expect missing policy or controls.
- [ ] **Implement:** Use a narrowly scoped current-user Windows Run entry with the installed executable quoted and only `--startup` as its argument. The pinned Tauri plugin delegates to a backend that defaults to dynamic machine/user placement and writes an unquoted executable path; do not use it here. Gate enable on a release binary whose canonical location matches the verified current-user NSIS install record for this app. If install evidence is absent or mismatched, report unavailable and do not write. Initialize the main window hidden in configuration; show it after successful setup for normal launches, never for startup launches. Preserve the existing tray and normal single-instance activation; when the single-instance callback receives `--startup`, leave the window untouched. Put the toggle in the shell so it works with no registered projects; don't add broad frontend autostart capability permissions.
- [ ] **Green:** Rerun targeted tests, binding export/check, `pnpm typecheck`, and `pnpm build`. In a disposable Windows VM, verify new/upgraded installs do not silently enable, enabled sign-in enters the tray without flashing the main window, tray Show works, a duplicate startup stays hidden, and disabling prevents relaunch after sign-out/sign-in. Also verify uninstall does not leave a broken startup entry; if NSIS does not clean it, add narrowly scoped current-user cleanup to this task. Report VM scenarios as untested if no VM is available.

## Integrated verification

- [x] Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, `pnpm test`, `pnpm typecheck`, and `pnpm build`. Record results; don't claim an installed startup run based on mocks or a successful build.
- [ ] Verify an Overview-to-Deployments transfer while Today shows an empty history, a GitHub rate-limit or authentication failure, and a closed Environment panel after Rescan. Use synthetic or explicitly authorized GitHub repository data. Keep related code, tests and docs together; if commits are authorized, stage only the task's files and use conventional commit messages without attribution.

### Windows candidate evidence

The December 3, 2026 worktree based on `dcfd20e` passed formatting, Clippy, and 104 Rust tests. A clean snapshot passed typecheck and 53 frontend tests. The unsigned current-user NSIS build succeeded for x64 with both lockfiles unchanged.

| Artifact | Bytes | SHA-256 |
| --- | ---: | --- |
| `Devpulse_0.1.1_x64-setup.exe` (Delivery Overview) | 5,554,746 | `f7b206e2695fa4d661b8aad361bb452e55fc1771f8a0d57f827a4074a52e0a79` |
| `Devpulse_0.1.0_x64-setup.exe` (upgrade baseline) | 3,491,245 | `ac0cc5c4730789966c1acd0f449c9749f40abcd85b3f41e7e3ca431c939c3109` |

The Delivery Overview candidate shares the earlier Phase 5 installer's filename and version. Use the checksum to distinguish the builds. The local handoff folder is `%USERPROFILE%\.devpulse-verification\delivery-20261203-174858\installers`; its parent contains the source manifest and build metadata.

**Not run:** Hyper-V denied access and Windows Sandbox was unavailable. Fresh install, the 0.1.0 upgrade and data migration, uninstall/reinstall, Windows sign-in and tray behavior, and GitHub Actions rendering in the packaged WebView still need acceptance in a disposable Windows guest. Follow the [Phase 5 installer checklist](2026-12-02-windows-installers.md) with the Delivery Overview checksum above.

## Upstream references

- [GitHub workflow runs](https://docs.github.com/en/rest/actions/workflow-runs) and [jobs by attempt](https://docs.github.com/en/rest/actions/workflow-jobs#list-jobs-for-a-workflow-run-attempt)
- [Mermaid rendering and security](https://mermaid.js.org/config/usage.html) and [Tauri autostart](https://v2.tauri.app/plugin/autostart/)
