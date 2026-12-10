# Project Inspection Implementation Plan

> **For agentic workers:** Use the repository's delegated direct route. Use superpowers:executing-plans to coordinate the work and superpowers:test-driven-development for each slice. Steps use checkbox syntax for tracking.

**Goal:** Reconnect moved projects, browse Git history and pending review work, and inspect Terraform dependencies without a plan.

**Architecture:** Keep project identity and trust in Rust and SQLite. Expose bounded, typed, read-only inspection through Tauri. React keeps working-tree, GitHub, and Terraform results independent so one failed source does not hide another.

**Tech Stack:** Rust, Tauri/Specta, SQLite/SQLx, Git, GitHub CLI, React Query, SVG, Vitest.

**Spec:** [Project folder, Git details, and Terraform topology](../specs/2026-12-09-project-inspection-design.md).

## Global constraints

- Preserve applied migration bytes, existing snapshot payloads, project history, and the Terraform preview workflow. Do not add mutating Git, GitHub, or Terraform actions.
- Scope current data and requests to the selected project and folder. Clear trust on a real move, and recheck trust before reading.
- Pass typed data over IPC, not subprocess output or raw configuration. Render user-controlled strings as text.
- For IPC changes, regenerate with `cargo run -p devpulse-desktop -- --export-bindings`; verify with `cargo test --locked -p devpulse-desktop --test bindings` and `pnpm typecheck`.

## Failure cases to verify

| Case | Expected behavior | Task |
| --- | --- | --- |
| A trust prompt outlives a folder change | Approval for the old folder cannot trust the new one. | 1 |
| A Terraform preview prompt outlives a folder change | Approval for the old folder cannot launch a preview in the new one, even if it is now trusted. | 1 |
| A previous Git page outlives a ref update | Offer a restart instead of combining two histories. | 2 |
| A shallow clone ends mid-lane | Mark the boundary without drawing a false root. | 2 |
| A PR's head SHA isn't available locally | Keep the PR and its badges visible, without an invented graph link. | 3 |
| A Windows junction points outside the project | Do not read the escaped Terraform directory. | 4 |

## Track A: Change the registered folder

### Task 1: Update the path without replacing the project

**Files:** Modify `crates/devpulse-core/src/{ports,service}.rs`, `crates/devpulse-adapters/src/sqlite.rs`, `src-tauri/src/{commands,lib}.rs`, `src-tauri/build.rs`, `src-tauri/capabilities/main.json`, `src/desktop.ts`, `src/views/{ProjectOverview,DeliveryStatus,EnvironmentView}.tsx`, and `src/App.tsx`. Test in `crates/devpulse-core/tests/project_trust.rs`, a SQLite integration test `crates/devpulse-adapters/tests/project_relocation.rs`, and `src/App.test.tsx`.

**Interfaces:** `ProjectService::relocate_project(id: Uuid, selected: &Path) -> Result<Project, CoreError>`; `ProjectRepository::relocate_project(id: Uuid, root: &Path) -> Result<Project, CoreError>`; native picker command `relocate_project(project_id: Uuid) -> Result<Option<Project>, CoreError>`. Cancel returns `None`.

- [x] Write tests: `relocation_preserves_id_notes_and_history`, `duplicate_or_same_root_preserves_existing_trust`, `approval_for_an_old_root_never_trusts_a_new_root`, and `preview_approval_for_an_old_root_never_launches_on_a_retrusted_root`. UI: cancel leaves the folder unchanged; a successful move shows the new path as untrusted and does not show old live details or reuse their run selection.
- [x] Run `cargo test --locked -p devpulse-core --test project_trust`, `cargo test --locked -p devpulse-adapters --test project_relocation`, and `pnpm test src/App.test.tsx` to see the new tests fail.
- [x] Reuse the native picker and root resolver. Serialize the mutation with same-project activity; apply path and trust together in SQLite without a migration. Reject duplicates and make identical paths a no-op. Bind trust and Terraform preview confirmation to the exact root shown, and check it inside the project gate before applying trust or launching a preview. Scope and clear live query state on success while retaining saved history by project ID.
- [x] Rerun the tests, binding checks and typecheck. Commit the relocation work unit.

## Track B: Git and pull requests

### Task 2: Add graph pages and working-tree details

**Files:** Create `crates/devpulse-core/src/git_history.rs`, `crates/devpulse-adapters/src/git_history.rs`, `crates/devpulse-adapters/tests/git_history.rs`, `src-tauri/src/git_history.rs`, `src/views/GitHistory.tsx`, `src/views/gitLanes.ts`, and colocated frontend tests. Extend the existing Git adapter, module registration, desktop wrappers, and app navigation.

**Interfaces:** `get_git_history(project_id: Uuid, cursor: Option<GitHistoryCursor>) -> Result<GitHistoryPage, CoreError>`; page includes ordered commits with full ID, ordered parent IDs, subject, author and date, branch pointers, the current HEAD, shallow boundaries, and an optional continuation. `get_git_changes(project_id: Uuid) -> Result<GitChanges, CoreError>`; file rows carry current and optional original path, index and worktree status, and a truncation flag on the result. `buildGitLanes(commits: readonly GitCommit[]): GitLaneRow[]` produces geometric instructions whose rows retain parent IDs for text alternatives.

- [x] Write Git fixture tests for diverging local and remote-tracking branches, detached and unborn HEAD, a multi-parent merge, a shallow boundary, and changed tips between page requests. Exercise porcelain names with tabs/newlines, rename source ordering, conflict records, one file changed in both index and worktree, and more than 200 paths. UI tests assert keyboard selection, correct parent text, and a separate uncommitted row.
- [x] Run `cargo test --locked -p devpulse-adapters --test git_history` and `pnpm test src/views/GitHistory.test.tsx src/views/gitLanes.test.tsx`; expect failures before implementation.
- [x] Read a bounded local commit page in topological order from HEAD and branch tips. Bind continuations to the captured tip set and reject stale cursors. Derive graph lanes from ordered parents using stable positions across pages. Reuse porcelain-v2 status for worktree details; do not open file contents. Display empty, shallow, truncated, and unavailable states separately.
- [x] Rerun tests, binding checks and typecheck. Commit the Git graph work unit.

### Task 3: List open GitHub pull requests

**Files:** Create `crates/devpulse-core/src/pull_requests.rs`, `crates/devpulse-adapters/src/github_pull_requests.rs`, `src-tauri/src/pull_requests.rs`, and `src/views/OpenPullRequests.tsx` with adapter fixtures and component tests. Reuse the GitHub origin resolution in `crates/devpulse-adapters/src/deployment_github.rs` and wire the Git view, desktop wrapper, command permissions and registration.

**Interfaces:** `list_open_pull_requests(project_id: Uuid, cursor: Option<PullRequestCursor>) -> Result<PullRequestPage, CoreError>`; page returns validated PR summaries, a continuation, and a typed remote availability state. Each summary carries number, title, author, draft, head/base branches, head SHA, canonical URL, and independent optional `review_required` and `viewer_review_requested` values.

- [x] Write fixture tests for multiple pages, both independent review fields (including both true), missing review information, viewer changes, drafts, and forked PRs. UI: absence of a matching local commit or a GitHub error never replaces the graph.
- [x] Run `cargo test --locked -p devpulse-adapters github_pull_requests` and `pnpm test src/views/OpenPullRequests.test.tsx`; expect failures before implementation.
- [x] Add bounded, paginated, read-only GitHub metadata lookups using the existing CLI sign-in. Bind continuation to repository and viewer. Validate canonical PR links, preserve unknown review state, and match commits only by full head SHA. Render independent badges and an explicit draft label.
- [x] Rerun tests, binding checks and typecheck. Commit the open-PR work unit.

## Track C: Terraform configuration topology

### Task 4: Read and render declared dependencies

**Files:** Create `crates/devpulse-core/src/terraform_topology.rs`, `crates/devpulse-adapters/src/terraform_topology.rs`, `crates/devpulse-adapters/tests/terraform_topology.rs`, `src-tauri/src/terraform_topology.rs`, and `src/views/TerraformTopology.tsx` with a component test. Wire it alongside `src/views/TerraformHistory.tsx`; leave the preview command and records unchanged.

**Interfaces:** `get_terraform_topology(project_id: Uuid, module_dir: Option<String>) -> Result<TerraformTopology, CoreError>`; default is the project root. Return declaration nodes, directed dependency edges, and typed warnings. Directory selection is confined to the trusted project root.

- [x] Write fixtures: references across two files, explicit and implicit references to the same node, module calls and data sources, unsupported inputs, malformed HCL, and empty and oversized modules. Ensure an escaped or replaced link cannot read outside the project and a test Terraform executable is never launched. UI: accessible dependency text remains available when graph rendering fails.
- [x] Run `cargo test --locked -p devpulse-adapters --test terraform_topology` and `pnpm test src/views/TerraformTopology.test.tsx`; expect failures before implementation.
- [x] Choose a native HCL parser that exposes traversals without evaluating expressions; verify it on the fixture before integrating. Bound file count, bytes, nodes, and edges before rendering. Read only native top-level module files through confined handles. Deduplicate edges; expose no expressions or argument values. Render an independent configuration view and a keyboard-accessible list.
- [x] Rerun tests, binding checks and typecheck. Commit the Terraform topology work unit.

## Final verification

- [x] Run `cargo fmt --all -- --check`, `cargo test --workspace --locked`, `pnpm typecheck`, `pnpm test`, and `pnpm build`.
- [x] Smoke-test in the Windows desktop app: move a registered fixture, confirm trust reset, load graph and PR pages, then inspect a Terraform directory. Report any scenarios not exercised.

## Verification record

- Windows desktop with disposable data: captured a Git snapshot, confirmed the commit graph and changed-file list, read a three-resource Terraform dependency chain without a plan, and verified that changing folders reset trust without losing the snapshot.
- Windows desktop with a fixture GitHub CLI response: loaded two PR pages, verified both badges on one PR and only the required-review badge on another, and selected the matching commit. Live GitHub authentication and external browser navigation were not exercised.
- Formatting, Clippy, the generated IPC contract, 125 Rust tests, 69 frontend tests, TypeScript checks, and the production frontend build passed.
- Relocation landed independently. Git history, open PRs, and Terraform topology share a single integration commit to keep their capability registrations, generated bindings, and app wiring in sync.
