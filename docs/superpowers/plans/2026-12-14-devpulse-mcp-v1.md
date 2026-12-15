# Devpulse MCP v1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let the user's personal Dot read the latest status of explicitly shared Devpulse projects by delegating to Codex on their connected Windows PC.

**Architecture:** Dot delegates to local Codex. Codex launches the Windows console helper `devpulse-mcp.exe` over stdio using a user-level MCP entry. The helper forwards only two typed read operations over a Windows named pipe to the running Devpulse app, which owns the consent checks and status data. No public server, tunnel, API key, or cloud mirror.

**Tech Stack:** Rust, Tokio, Windows named pipes, SQLite, Tauri/Specta, React, and the verified `rmcp` 3.14.0 SDK.

**Spec:** [Original Dots-first design](../specs/2026-12-14-devpulse-mcp-v1-design.md). This plan supersedes its tunnel transport and acceptance path. Keep its read-only tools, explicit project sharing, and no Terraform persistence change.

## Verified Milestone

- [x] The user's personal Dot delegated a Windows Codex task and returned the exact `devpulse_probe` fixture as successful MCP structured output with a user-level stdio registration. The earlier project-scoped registration worked locally but not in the delegated task. The temporary user-level probe entry was removed. See the [test runbook](../../mcp/dots-setup.md).
- Direct MCP calls inside Dot chat, offline access, and unattended Windows startup are not part of this result or v1.

## Global Constraints

- MCP sharing is off by default. Require current folder trust and separate, explicit project opt-in. Unknown, unshared, and untrusted IDs are indistinguishable to the agent.
- Expose only saved or in-memory observations. No shell, writes, arbitrary paths, provider calls, refreshes, file contents, raw output, secrets, URLs, or cloud storage. Existing Terraform checks and preview stay unchanged.
- The PC must be online and connected to the Dot, with Devpulse running, for a fresh report. An unavailable app is not an empty or healthy workspace.
- The helper does not open SQLite, the project folders, or any network listener. The Windows user account is the local boundary; this is not isolation from other processes already running as that user.

## Review Focus

- Desktop offline still allows tool discovery, but both tools return unavailable, not an empty success (Task 1).
- Another Windows user or a remote client cannot access the pipe; malformed requests and oversized frames do not run handlers (Task 1).
- Unknown ID, no sharing, trust revocation, and relocation fail closed; regranting trust does not re-share the project (Task 2).
- An unborn/detached Git snapshot, missing upstream, old monitor records, or missing Terraform result cannot be mistaken for healthy (Task 2).
- Registration in a project or a direct local test does not count as a release check for a Dot (Task 3).

### Task 1: Add the stdio helper and private Windows transport

**Files:** Create `src-tauri/src/bin/devpulse-mcp.rs`, `src-tauri/src/agent_ipc.rs`, `src-tauri/src/agent_mcp.rs`, and `src-tauri/tests/agent_mcp_transport.rs`. Modify `src-tauri/Cargo.toml`, `Cargo.lock`, `src-tauri/src/lib.rs`, and `src-tauri/src/runtime.rs`.

**Interfaces:** `AgentRequest::ListProjects { limit, cursor }` and `AgentRequest::GetProjectStatus { project_id }`, with a corresponding typed `AgentReply`. Use protocol version 1, one length-prefixed UTF-8 JSON request/reply per pipe connection, a 16 KiB request cap, 64 KiB response cap, and a three-second round-trip timeout. The Tokio pipe is local-only, scoped to the current Windows user, and hosted by the desktop process. The console helper presents MCP tools `list_projects` and `get_project_status`; before Task 2 their production replies are unavailable.

- [x] **Write failing tests:** Assert stdio has only the two planned tools and no extra stdout logs; broken/missing IPC returns unavailable. Assert another Windows account is not granted access, remote connections are rejected, first pipe instance cannot be replaced, and mismatched versions, unknown operations, oversized frames, and timeouts never reach a read handler.
- [x] **Run red:** `cargo test --locked -p devpulse-desktop --test agent_mcp_transport`. Expect missing transport or failing assertions.
- [x] **Implement:** Use the pinned SDK's stdio transport. Create the pipe with an explicit DACL for the desktop process's current user SID; do not use the default pipe ACL. Specify remote rejection and first-instance ownership. Constrain access and handle lifetime in the Windows adapter. An occupied endpoint or security setup failure disables the bridge without breaking Devpulse. Close the endpoint when Devpulse quits. Keep errors sanitized and logs off stdout.
- [x] **Run green:** Repeat the transport tests; assert a synthetic provider invokes successfully without project data, network listeners, or an API key.

### Task 2: Query a filtered status summary from the app

**Files:** Create the next available migration (`crates/devpulse-adapters/migrations/0007_agent_project_sharing.sql` if free), `src-tauri/src/agent_status.rs`, and `src-tauri/tests/agent_status.rs`. Modify `crates/devpulse-adapters/src/sqlite.rs`, `src-tauri/src/runtime.rs`, and `src-tauri/src/agent_ipc.rs`.

**Interfaces:** `list_projects({ limit?, cursor? }) -> { projects: [{ project_id, display_name }], next_cursor? }`, ordered by opaque project ID with at most 50 results per page. `get_project_status({ project_id }) -> { git, monitors, terraform }`. Each signal uses `{ availability, observed_at?, summary? }`, with availability `current`, `stale`, `not_checked`, or `unavailable`, and UTC timestamps. Identity values are opaque IDs, never paths.

- [x] **Write failing tests:** Shared and trusted is visible; known-but-unshared and unknown IDs return the same generic error. Revoke, retrust, and relocate clear sharing across restart. Seed omitted fields with marker strings and assert none serialize. Cover detached/unborn/no-upstream Git, stale monitors, and a missing Terraform check.
- [x] **Run red:** `cargo test --locked -p devpulse-desktop --test agent_status`. Expect missing facade or failing assertions.
- [x] **Implement:** Persist opt-in in a project-FK table with delete cascade. Enforce current trust and sharing at the app boundary. Remove sharing in the same SQLite transaction as revocation or canonical-root change; synchronize status authorization with sharing, trust, and relocation mutations. Stamp newly saved Git and monitor observations with the current opt-in's generation and share only matching observations. Keep the desktop history unchanged; a relocated or re-shared project must not disclose observations from a previous folder or opt-in. Build allowlisted summaries from those observations and the current folder's in-memory Terraform check. Use ten minutes as the initial Git/Terraform stale threshold; summarize at most eight recent monitor observations from a two-minute window without presenting them as a complete batch. Never start a check from MCP. CI/deployment summaries and a separate CLI are out of scope.
- [x] **Run green:** Repeat the tests and verify that actual tool invocations use the same consent checks through the pipe.

### Task 3: Add sharing controls, Windows setup, and the release test

**Files:** Modify `src-tauri/src/commands.rs`, `src-tauri/src/lib.rs`, `src-tauri/build.rs`, `src-tauri/capabilities/main.json`, `src/desktop.ts`, `src/views/ProjectOverview.tsx`, `src/App.test.tsx`, the Windows installer/build configuration, `docs/mcp/dots-setup.md`, and `README.md`; regenerate `src/bindings.ts`.

**Interfaces:** Desktop-only `get_project_agent_sharing(project_id) -> bool` and `set_project_agent_sharing(project_id, shared) -> bool`. Overview labels the toggle **Share status with agents**, explains what leaves the PC, and disables opt-in for untrusted projects. Document a manually installed user-level Codex MCP named `devpulse` targeting the packaged console helper; do not register it silently.

- [x] **Write failing tests:** Share defaults off; only an explicit action opts a project in; failure preserves the prior value; revoke/relocate/retrust does not restore sharing. Verify the packaged helper emits clean stdio when launched by Codex on Windows.
- [x] **Run red:** `pnpm test src/App.test.tsx`. Expect the sharing assertions to fail.
- [x] **Implement and run green:** Wire the main-window grants and sharing UI. Export bindings with `cargo run -p devpulse-desktop --bin devpulse-desktop -- --export-bindings`. Include the helper in Windows packaging and document manual registration, removal, and PC/app availability. Rerun focused UI, binding, and native transport tests.
- [x] **Run release gates:** `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace`, `pnpm typecheck`, `pnpm test --maxWorkers 2`, and the Windows installer build. Verify the release installer payload and smoke-test its extracted helper without installing it.
- [ ] **Verify from the actual personal Dot:** Use a scratch data directory and a user-level MCP registration. Set the same scratch `DEVPULSE_DATA_DIR` and random UUID `DEVPULSE_AGENT_INSTANCE` on the desktop and helper so the test cannot reach a production pipe. From a Dot-delegated local Codex task, list and read one shared fixture, deny an unshared fixture by direct ID, revoke sharing and deny subsequent reads, restart and confirm access doesn't expand, then stop Devpulse and confirm unavailable. A local manually started MCP call alone does not pass the release test.

## Implementation evidence (2026-12-15)

- Native focused checks passed for Windows pipe ACLs and reconnect (9 tests), consent storage and observation generation (13 tests), status projection and authorization (11 tests), the Tauri sharing ACL, and generated bindings. TypeScript typecheck and all 86 frontend tests passed.
- An isolated x64 NSIS test bundle contained both executables. Running them from the unpacked installer against a scratch database verified opt-in, old-history exclusion, narrow Git/monitor summaries, unshared/unknown denial, revocation, no history leak on re-share, and an unavailable error after stopping the scratch app.
- The full Windows workspace suite passed all 168 Rust tests, formatting, and strict Clippy. The unsigned x64 release NSIS installer contained both executables; its extracted release helper separately passed the same scratch IPC smoke against the isolated desktop. The normal installed app was not upgraded.
- The user's personal Dot already passed the synthetic stdio probe. The release check above still needs a real delegated call to the integrated helper; no user-level Devpulse MCP entry was added and no production data was shared.
