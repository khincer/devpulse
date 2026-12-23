# Project Planning Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship local per-project tasks, linked roadmap milestones and durable task-reminder inboxes.

**Architecture:** Separate core planning models/port from SQLite implementation and desktop dispatch. React accesses generated typed desktop commands; SQLite is authoritative and UI events only invalidate queries. Native notifications are a final gated increment.

**Tech Stack:** Existing Rust/chrono/sqlx SQLite, Tauri/Specta, React/TanStack Query, Vitest/Testing Library; no new dependency for the core increment.

**Spec:** `docs/superpowers/specs/2026-12-22-project-planning-design.md`

## Global Constraints

- Native coding sessions are the next phase. Do not touch Tsukuru, add MCP tools/content, create real example tasks, enable Windows startup, commit, or create a branch as part of this work.
- Local planning edits do not require folder trust and never execute project tools.
- Title trimmed and required, at most 200 Unicode scalars; details at most 8,000 scalars.
- Dates are validated `YYYY-MM-DD` in years 0001–9999.
- No guarantee of timely notifications after Quit, no service or OS scheduled tasks.
- Generated technical artifacts and UI copy are English.
- Preserve pre-existing staged/unstaged Terraform/local-health work; do not reset or stage unrelated files.
- Receipt mode is unmanaged/off in this environment: status validation encountered Access Denied for `.git` while printing off; do not run review gates or claim receipt approval.

## Review Focus

1. Stale project editors must not overwrite a newer revision (Tasks 1, 4).
2. Foreign-project milestone IDs must never associate records across projects (Tasks 1, 4).
3. Repeated dispatcher ticks after restart/clock reversal must not duplicate reminders (Task 2).
4. Concurrent snooze/dismiss/completion must have one consistent result (Tasks 2, 5).
5. DST gaps/repeated times must not silently schedule a different instant (Tasks 1, 5).

## Interface contract

Create `crates/devpulse-core/src/planning.rs`, exported from `src/lib.rs` in that crate. Public serializable/Specta-compatible models use UUIDs, strings for wire dates/timestamps, `i32` revisions/positions and serde snake_case enums:

- `TaskStatus`: Todo, InProgress, Blocked, Done. `MilestoneState`: Planned, InProgress, Done.
- `ReminderInput { at: String, zone: String, offset_minutes: i32 }`.
- `TaskInput { title: String, details: String, status: TaskStatus, due_date: Option<String>, milestone_id: Option<Uuid>, reminder: Option<ReminderInput> }`.
- `ProjectTask { id: Uuid, project_id: Uuid, revision: i32, created_at: String, updated_at: String, input: TaskInput }`.
- `MilestoneInput { title: String, target_date: Option<String>, state: MilestoneState, position: i32 }`.
- `ProjectMilestone { id: Uuid, project_id: Uuid, revision: i32, input: MilestoneInput }`.
- `ProjectPlan { tasks: Vec<ProjectTask>, milestones: Vec<ProjectMilestone> }`.
- `ReminderOccurrence { id: Uuid, project_id: Uuid, task_id: Uuid, reminder_revision: i32, title: String, scheduled_at: String, processed_at: String, acknowledged_at: Option<String>, actionable: bool }`.
- `PlanningError`: ProjectNotFound, ItemNotFound, InvalidInput, Conflict, Storage. Keep separate from CoreError to avoid unrelated exhaustive matches.

`PlanningRepository: Send + Sync` async methods (all return `Result<..., PlanningError>`):

- `get_project_plan(project_id: Uuid) -> ProjectPlan`
- `save_project_task(project_id: Uuid, id: Option<Uuid>, expected_revision: Option<i32>, input: TaskInput, now: String) -> ProjectTask`
- `delete_project_task(project_id: Uuid, id: Uuid, expected_revision: i32) -> ()`
- `save_project_milestone(project_id: Uuid, id: Option<Uuid>, expected_revision: Option<i32>, input: MilestoneInput) -> ProjectMilestone`
- `delete_project_milestone(project_id: Uuid, id: Uuid, expected_revision: i32) -> ()`
- `process_due_reminders(now: String) -> u32` (new occurrences count)
- `list_reminder_inbox() -> Vec<ReminderOccurrence>` (unacknowledged, deterministic scheduled_at/id order)
- `dismiss_reminder(id: Uuid, now: String) -> ()`
- `snooze_reminder(id: Uuid, input: ReminderInput, now: String) -> ProjectTask`

The timestamp arguments are trusted backend/test clock values, never renderer-supplied command parameters. Validate model text/date/reminder input in core helpers before storage. New records require both id/revision absent, updates both present. Save increments task revision, but reminder revision changes only on reminder scheduling/cancellation (not unrelated task text edits). Overflow rejects as Conflict. Snooze changes task revision and reminder revision atomically. Deleting milestones bumps revisions of unlinked tasks.

## Task 1: Task and milestone persistence

**Files:** Create `crates/devpulse-core/src/planning.rs`, `crates/devpulse-core/tests/planning.rs`, `crates/devpulse-adapters/migrations/0008_project_planning.sql`, `crates/devpulse-adapters/src/sqlite/planning.rs`, `crates/devpulse-adapters/tests/project_planning.rs`; modify core `src/lib.rs`, adapters `src/sqlite.rs`.

**Interfaces:** Produce models/PlanningRepository above; implement for SqliteProjectRepository in a child module of sqlite so its private pool remains private externally. Do not expand ProjectRepository and force unrelated test stores to implement planning.

- [ ] Write core validation tests: blank/201-scalar title, 8,001-scalar details, invalid leap day/date format, invalid timestamp/offset and zone bounds reject; 200-scalar title and 8,000-scalar details pass.
- [ ] Run `cargo test -p devpulse-core --test planning`; observe missing implementation failure.
- [ ] Implement core types and validation.
- [ ] Write repository tests for create/update/delete/reopen, `Conflict` on stale revision, missing project, untrusted project allowed, cross-project milestone rejection, deterministic order, milestone deletion unlinking, and relocation preserving rows. Add migration-from-existing-projects/notes fixture assertion.
- [ ] Run `cargo test -p devpulse-adapters --test project_planning`; observe missing persistence failure.
- [ ] Add normalized schema, checks/indexes and transactional repository implementation. Add `mod planning;` in sqlite.rs. Task reminder and occurrence tables are created here for Task 2.
- [ ] Re-run both commands; all tests pass. No commits.

## Task 2: Durable reminder reconciliation

**Files:** Extend core `planning.rs`, adapters `src/sqlite/planning.rs`; create `crates/devpulse-adapters/tests/project_reminders.rs`.

**Interfaces:** Produce process/list/dismiss/snooze repository methods above. Unique occurrence key is `(task_id, reminder_revision)`; task reminder row keeps independent revision and canonical UTC time. No timer or OS API in this layer.

- [ ] Write tests: due instant materializes once; future instant does not; reopen/catch-up and backward/forward clocks; identical repeated processing yields zero new rows; editing details does not refire; rescheduling supersedes older actions; done/delete cancel; reopen-done does not resurrect.
- [ ] Write race tests using independent connections: dismiss versus snooze admits one winner (`Conflict` for second); completion versus dispatcher leaves no actionable canceled reminder; two dispatchers create one occurrence. Assert all rows as well as returned counts.
- [ ] Run `cargo test -p devpulse-adapters --test project_reminders`; observe failures for missing behavior.
- [ ] Implement transactional processing/actions with bounded due batches (100 per transaction; subsequent ticks drain backlog). Missing/stale/acknowledged occurrence actions return Conflict; list computes actionability against current reminder/task state and omits canceled occurrences from actionable results.
- [ ] Re-run reminder and project-planning tests; all pass.

## Task 3: Desktop commands, ACL and background reconciliation

**Files:** Create `src-tauri/src/project_planning.rs`, `src-tauri/tests/planning_acl.rs`; modify `src-tauri/src/{lib,runtime}.rs`, `src-tauri/build.rs`, `src-tauri/capabilities/main.json`, `src-tauri/tests/bindings.rs`, generated `src/bindings.ts`, `src/desktop.ts`.

**Interfaces:** Commands match repository method names except internal `process_due_reminders` is not renderer-exposed; omit trusted now arguments and generate UTC in backend. Event `PlanningChanged { project_id: Option<Uuid> }` invalidates affected project plus global inbox. Add corresponding camelCase desktop methods and friendly PlanningError messages.

- [ ] Add failing bindings/ACL contract assertions for all eight renderer commands and planningChanged event; assert no reminder processing or MCP mutation command exposed.
- [ ] Run `cargo test -p devpulse-desktop --test planning_acl --test bindings`; observe expected contract failure.
- [ ] Wire commands in Specta runtime list, Tauri build manifest AND main capability. Add event to collected events. Serialize SQLite results, no arbitrary folder arguments.
- [ ] Add a separate backend reminder loop (two-second poll, immediate first pass), calling process_due_reminders with UTC wall-clock. Emit only after successful commit/new rows; catch/log redacted storage errors and retry next tick. Do not alter monotonic Scheduler semantics or filter reminders by project trust.
- [ ] Regenerate via `cargo run -p devpulse-desktop -- --export-bindings`; re-run desktop contract tests and `pnpm typecheck`. Expect success and exact generated bindings match.

## Task 4: Plan tab, tasks and roadmap

**Files:** Create `src/views/ProjectPlan.tsx`, `src/views/ProjectPlan.css`, `src/views/ProjectPlan.test.tsx`; modify `src/App.tsx`, `src/ui.tsx` only if a new icon is necessary, `src/ProjectInspection.test.tsx`.

**Interfaces:** `ProjectPlan({ projectId }: { projectId: string })`; query key `['project-plan', projectId]`. Consume desktop getProjectPlan/save/delete task/milestone methods. Export `planKey(projectId: string)`.

- [ ] Write failing accessible interaction tests for task creation/status/date/filter/edit/delete, milestone create/reorder/link/progress/delete unlink, server-error draft retention, stale-revision conflict reload, project-switch draft reset, and cross-project query separation.
- [ ] Run `pnpm test src/views/ProjectPlan.test.tsx src/ProjectInspection.test.tsx`; observe missing Plan tab/feature failures.
- [ ] Implement Plan tab and Tasks/Roadmap subviews following ProjectNotes query/mutation/focus patterns. Reorder updates only changed milestones with revisions; partial conflict refetches authoritative order without claiming success.
- [ ] Add subscription cleanup and event-driven cancel/invalidate/refetch for project plan/inbox without leaking previous project state.
- [ ] Re-run focused tests and typecheck; all pass.

## Task 5: Reminder editing, global inbox and overview summary

**Files:** Create `src/views/ReminderInbox.tsx`, `src/views/ReminderInbox.test.tsx`, `src/views/planningTime.ts`, `src/views/planningTime.test.ts`, `src/views/PlanningSummary.tsx`, `src/views/PlanningSummary.test.tsx`; extend ProjectPlan component/tests and `src/App.tsx`, `src/views/ProjectOverview.tsx`.

**Interfaces:** `ReminderInbox({ onOpenTask }: { onOpenTask: (projectId: string, taskId: string) => void })`; `PlanningSummary({ projectId, onOpenPlan }: { projectId: string, onOpenPlan: () => void })`; inbox key `['reminder-inbox']`. Add optional selected task ID to ProjectPlan navigation. `resolveLocalReminder(local: string, offsetMinutes: number): ReminderInput` rejects a local-time/offset combination unless it round-trips on the device; display zone from device Intl API, UTC computed with explicit offset.

- [ ] Write time tests under explicit controlled device timezone: spring gap rejects, repeated hour requires offset selection, UTC round-trip/offset consistency holds, dates stay date-only. Write UI tests for no reminder from due date alone, reminder schedule/cancel, dismiss/snooze, stale action errors, missed summary, canceled tasks, global inbox project/task navigation, loading/error/retry and keyboard focus.
- [ ] Run `pnpm test src/views/planningTime.test.ts src/views/ReminderInbox.test.tsx src/views/PlanningSummary.test.tsx src/views/ProjectPlan.test.tsx`; observe expected missing behavior failures.
- [ ] Implement input with resolved instant/offset preview and explicit repeated-time choice; surface unsupported zone/time validation rather than silently normalizing. Render local dates/times with saved zone/offset context; no arbitrary-zone picker.
- [ ] Add global Reminders navigation and overview summary (overdue/upcoming incomplete tasks, next reminder), keeping subscriptions separate from component mounting. Backend continues while hidden; UI clearly states Quit stops delivery.
- [ ] Run focused tests and full verification below. All must pass before claiming core delivery.

## Task 6: Optional Windows notification increment (blocked gate, not core delivery)

**Files:** None until gate passes; eventual scope `src-tauri/src/reminder_notifications.rs`, settings UI/tests, dependency/lockfile and capability registrations, repository dispatch-attempt fields/tests.

- [ ] Confirm the desired opt-in delivery setting and verify current plugin/API compatibility and installed Windows behavior before adding a dependency. If unverified, ship inbox only and report native delivery deferred.
- [ ] If authorized and verified, write failing fake-sink tests: one attempt per occurrence, denied permission, failed/ambiguous send, restart, cancellation/revision race and catch-up summary rather than burst.
- [ ] Implement durable claim-before-send with no automatic retry for ambiguous attempts; persist inbox regardless of sink failure. Never use notification buttons to mutate tasks or approve tools.
- [ ] Verify an installed build with permission enabled/disabled, window hidden, explicit Quit/relaunch and sleep/resume. Record observed behavior; do not claim delivery after Quit or that accepted means seen.

## Full verification and handoff

- [ ] Run `pnpm typecheck`, `pnpm test`, `pnpm build`.
- [ ] Run `cargo +stable fmt --all --check`, `cargo +stable clippy --locked --workspace --all-targets -- -D warnings`, `cargo +stable test --locked --workspace`.
- [ ] Run `pnpm tauri build --debug --no-bundle` as in `.github/workflows/ci.yml`; do not install/deploy.
- [ ] Inspect final diff/status against baseline; report pre-existing failures separately and all commands actually run. No commits or branch creation unless separately requested.

## Self-review

Scope maps to Tasks 1–5; optional native delivery is explicitly gated in Task 6. All five review-focus conditions have tests assigned. Models and commands share the contract above; reminder revision intentionally differs from task revision. Existing project removal/archive is not implemented; cascade compatibility is covered by schema and tests. Native sessions/Tsukuru/MCP remain excluded. This document is an execution handoff, not a claim that any feature or test has been implemented.

## Execution record — 2026-12-22

Tasks 1–5 are implemented; Task 6 remains deferred. The original checklist above is retained as the implementation brief, not a per-assertion verification claim.

- Ruling: use typed JSON payloads with relational IDs/revisions/FKs and indexed UTC reminder deadlines, rather than duplicating every field into columns. This follows the existing repository serialization style; status filtering/order currently occurs in memory and could need dedicated columns for much larger projects.
- Reminder identity compares canonical UTC instants, not display-zone metadata, so timezone-only edits cannot refire an occurrence.
- Added regression coverage for stale initial inbox reads, keyboard-focus restoration, and explicit stale-editor reload/discard.
- Frontend verification: typecheck, 25 files / 164 tests, production build passed. Desktop debug build without bundling passed; no installation performed.
- Final `cargo +stable test --locked --workspace`: 187 tests passed, including background reconciliation; no failures.
- Rust formatting passed. Strict workspace Clippy is blocked by existing `manual_is_multiple_of` and `chunks_exact_to_as_chunks` warnings in `terraform_discovery_windows.rs:67,73`; those unrelated semantics were left unchanged.
- No native sessions, Tsukuru changes, MCP planning exposure, commits, branches, or live reminder data were created. Receipt delivery remains disabled/unmanaged; no receipt approval is claimed.
