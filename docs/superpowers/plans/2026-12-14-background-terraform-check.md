# Background Terraform Check Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Report each trusted project's latest static Terraform root check in Overview, even if the Terraform tab was never opened.

**Architecture:** Add a summary to the existing bounded topology read, then schedule root-only inspections using the existing desktop scheduler and per-project activity gate. Keep results in memory and publish a typed change event so Overview reloads only the relevant summary.

**Tech Stack:** Rust, Tokio, Tauri/Specta, React, TanStack Query, Vitest.

**Spec:** [Background Terraform configuration check](../specs/2026-12-14-background-terraform-check-design.md)

## Global Constraints

- Check the project root immediately on eligibility and then about every five minutes, including when Devpulse is in the tray. Reuse scheduler backoff.
- Do not recurse into module folders, read state, start Terraform, or contact providers.
- Leave the manually confirmed preview and manual topology module selection unchanged.
- Do not persist results or add dependencies.

## Review Focus

- A valid file containing only variables or comments produces no graph nodes but still counts as configuration (Task 1).
- Unsupported files and incomplete enumeration must not be reported as a clean absence (Task 1).
- Revoke then regrant trust between scheduler ticks must not resurrect a stale summary or delay the first check of the new eligibility period (Task 2).
- A read failure must show unavailable with a timestamp and back off, while warnings and an empty root are successful check outcomes (Task 2).
- An event for project A while project B is selected must not replace or refetch B's result (Task 2).

### Task 1: Classify a bounded root scan

**Files:** Modify `crates/devpulse-adapters/src/terraform_topology.rs` and `crates/devpulse-adapters/src/lib.rs`; test via `crates/devpulse-adapters/tests/terraform_topology.rs`.

**Interfaces:** Add `inspect_terraform_root(root: &Path) -> Result<TerraformRootStatus, CoreError>` and `TerraformRootStatus::{ConfigurationRead, Warnings, NoRootConfiguration}`. The existing `inspect_terraform_topology(root: &Path, module_dir: Option<&str>) -> Result<TerraformTopology, CoreError>` remains unchanged.

- [ ] **Write failing fixture tests:** Assert `ConfigurationRead` for a root containing a valid resource and for a root containing only a comment; `Warnings` for invalid syntax, unsupported configuration, or an incomplete enumeration; `NoRootConfiguration` for a root with no configuration and a root with only a nested module. A missing root returns an error.
- [ ] **Run red:** `cargo test --locked -p devpulse-adapters --test terraform_topology`. Expect the new interface to be missing.
- [ ] **Implement:** Return native-file presence from the existing bounded enumeration through a private inspection result shared by the topology and summary entry points. Warnings take precedence over presence or absence; do not walk a second time. Preserve current graph IPC behavior and file-opening protections.
- [ ] **Run green:** `cargo test --locked -p devpulse-adapters --test terraform_topology`. Expect all existing and new fixture tests to pass.

### Task 2: Schedule and surface root check results

**Files:** Modify `crates/devpulse-core/src/scheduler.rs`, `crates/devpulse-core/tests/scheduler.rs`, `src-tauri/src/runtime.rs`, `src-tauri/src/commands.rs`, `src-tauri/src/lib.rs`, `src/desktop.ts`, `src/views/ProjectOverview.tsx`, `src/App.test.tsx`, and `README.md`. Create `src-tauri/src/terraform_check.rs` for check state and `src-tauri/tests/terraform_check.rs` for integration tests; the desktop library target disables unit tests. Regenerate `src/bindings.ts`.

**Interfaces:** Add `Scheduler::sync_targets_immediate(targets: impl IntoIterator<Item = (Uuid, Duration)>)` without changing existing `sync_targets` timing. Expose `get_terraform_check(project_id: Uuid, state: State<'_, AppState>) -> Result<Option<TerraformCheckSummary>, CoreError>`, `TerraformCheckSummary { status: TerraformCheckStatus, checked_at: DateTime<Utc> }`, and `TerraformCheckChanged { project_id: Uuid }`. Status is one of `configuration_read`, `warnings`, `no_root_configuration`, or `unavailable`. Frontend consumes `desktop.getTerraformCheck(projectId)` and `desktop.onTerraformCheckChanged(notify)`.

- [ ] **Write failing tests:** Fake clock asserts a new Terraform target is due immediately, repeat is due after 300 seconds, a failure delays retry, and ordinary scheduler targets still wait one interval. Native check-state tests assert invalidating a project clears its result and makes its previous schedule key stale, including revoke/regrant, relocation, and a queued check from before invalidation. An unavailable result is timestamped and marks the scheduled task failed; warnings and no configuration do not. Overview tests assert waiting vs untrusted, all four completed statuses, timestamp, a result refresh for the active project without opening Terraform, and no refetch when a different project emits the event.
- [ ] **Run red:** `cargo test --locked -p devpulse-core --test scheduler`, `cargo test --locked -p devpulse-desktop --test terraform_check`, and `pnpm test src/App.test.tsx`. Expect missing scheduler and summary interfaces or the new assertions to fail.
- [ ] **Implement native scheduling:** Add a dedicated 300-second Terraform poll to the native scheduler. Bind each eligibility period to a fresh scheduler UUID distinct from the project UUID; sync only trusted entries and resolve the lease back to the project and its eligibility key. Use the same per-project activity gate as topology/trust/relocation, recheck trust and lease key under the gate before scanning, and write the summary while still holding that gate. Use the blocking pool for synchronous filesystem inspection. Invalidate the key and result on actual folder changes or successful trust revocation under the same gate. Do not hold the cache lock while scanning. Stale leases must neither scan nor publish. Record genuine inspection failures as unavailable and report failure to scheduler; treat completed reads as success.
- [ ] **Implement desktop and Overview:** Register the summary command and event with Tauri/Specta. Keep reads scoped to current trust and folder, and use a project-ID/root-scoped React Query key. Listen for changes before fetching so the initial update cannot be missed; invalidate only the affected project and clear old summaries when its trust or folder changes. Keep untrusted separate from waiting. Document the five-minute background behavior and manual-preview distinction.
- [ ] **Regenerate bindings:** `cargo run -p devpulse-desktop -- --export-bindings`. Expect the new command and event. Do not hand-edit generated bindings.
- [ ] **Run green:** Repeat focused tests, then run `cargo test --locked -p devpulse-desktop --test bindings`, `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace`, `pnpm typecheck`, `pnpm test`, and `pnpm build`.
- [ ] **Smoke on Windows:** Launch with a scratch `DEVPULSE_DATA_DIR`. Register and trust one fixture with native `.tf` and another without it; confirm both statuses from Overview without opening Terraform. Change a valid file to invalid and verify the status changes within a cycle with the app in the tray. Revoke trust and confirm the prior result is hidden; confirm manual preview still asks for confirmation.
- [ ] **Delivery:** Keep behavior, tests, bindings, and README in one conventional feature commit if committing. Rollback boundary: revert the static-check feature changes without touching existing preview, snapshot scheduling, or monitoring.

## Verification Results

- Focused adapter, scheduler, native state, main-window ACL, and Overview tests went red before implementation and passed after it.
- Passed on Windows: formatting, strict workspace Clippy, workspace tests (134), typecheck, frontend tests (80 with `--maxWorkers 2`), and the desktop debug build without bundling.
- In an isolated Windows app instance, Overview showed both the configured and empty fixtures. Editing the configured fixture to invalid syntax while the app was in the tray updated Overview to **Configuration warnings**. Manual preview still prompted for confirmation; canceling reported that no command ran.
- Trust revocation and folder changes were covered by automated tests, not the Windows UI smoke.
