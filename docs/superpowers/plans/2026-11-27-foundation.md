# Devpulse Foundation Implementation Plan

> **For agentic workers:** Use test-driven development and verify each task before handoff.

**Goal:** Deliver a Windows desktop foundation that registers projects, captures and compares local Git snapshots, and keeps them refreshed from the system tray.

**Architecture:** Core owns the trust gate and use case; Windows Git and SQLite implement ports. The desktop host will call the same use case rather than own the policy.

**Tech stack:** Rust, Tokio, SQLx SQLite, Git; Tauri and React in the follow-on.

**Spec:** Devpulse v2 and the approved explicit, revocable folder trust policy.

## Constraints

- No project CLI before trust. Revoking trust blocks subsequent CLI launches.
- Core has no process, SQLite, or Tauri dependency.
- No arbitrary command, credentials, or raw CLI error output across IPC.

## Initial backend slice

- [x] Establish the Cargo core and adapters crates.
- [x] Test that registering a folder starts untrusted, denied capture does not call Git, granting trust permits snapshot capture, and revocation denies another capture.
- [x] Implement the project repository and Git inspector ports and call them through one application use case.
- [x] Exercise SQLite reopen/persistence and Git porcelain parsing with deterministic tests. Handle unborn HEAD and paths with spaces.
- [x] Run formatting, workspace tests, and Clippy.

## Desktop workflow

- [x] Connect a single `ProjectService` to typed Tauri commands and generated TypeScript bindings.
- [x] Use the native folder picker; registration never grants trust. Keep arbitrary filesystem and shell invocation outside the webview.
- [x] Display capture and history, including upstream drift and changes between snapshots.

## Background refresh

- [x] Drive trusted projects through a deterministic scheduler with bounded backoff, jitter, and no overlapping scheduled capture for a target.
- [x] Refresh on demand from the tray, notify the webview after persistence, and preserve a single running instance.
- [ ] Verify close-to-tray, restore, and explicit Quit in a native click-through.

## Local environment and storage

- [x] Report local CLI availability and safe version metadata; display .env key names and whether a value exists, plus OS variable names only.
- [x] Verify core redaction and snapshot comparison with deterministic unit tests.
- [x] Add metadata-only storage for later phases, without exposing deploy or Terraform execution in Phase 1.

## Delivery checks

- [x] Run Rust formatting, Clippy, workspace tests, frozen pnpm install, frontend tests and typecheck, and a Windows debug Tauri build.
- [x] Launch the native window with isolated storage, confirm it creates the database and logs, and confirm a second launch exits while the first stays open.
- [x] Verify the packaged app schedules a real Git capture for a trusted fixture but not an untrusted fixture, and that the snapshot survives restart.
- [x] Update the root README with the project tree, boundaries, startup, and verification commands.

### Native click-through

The Windows debug build, strict Clippy, 29 Rust tests, and 7 frontend tests passed locally. Native process checks covered startup, single-instance behavior, scheduled capture, and persistence across restart. The interactive tray sequence below was not exercised.

Use a scratch Git worktree and set `DEVPULSE_DATA_DIR` to an absolute scratch directory.

1. Add the folder and cancel the native trust prompt. Capture must remain disabled.
2. Grant trust, capture two snapshots, and compare them. Verify the environment page shows only key names and value presence.
3. Close the window. Use **Show / Hide** to restore it and **Refresh All** to capture a new snapshot. Use **Quit** to exit.
4. Start Devpulse again and verify the saved project trust and snapshot history remain.
