# Local Monitoring Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans. Steps use checkbox syntax for tracking.

**Goal:** Check trusted project HTTP endpoints and Windows process names without controlling either, and keep recent results available offline.

**Architecture:** The existing project service checks trust before invoking a local probe and stores sanitized observations in SQLite. The desktop scheduler and manual action use the same path; React reads the stored history through generated IPC.

**Tech stack:** Rust, SQLite, Tauri Specta, React, TanStack Query.

**Scope:** Read-only local monitoring, with no deployment, Terraform, remote URL, or process lifecycle action.

## Tasks

- [x] Add the core probe contract and bounded per-project history. Prove untrusted checks do not invoke the probe and saved history is still readable.
- [x] Add strict optional manifest loading and local-only adapters. Test loopback success, unhealthy status, redirect isolation, and invalid configuration without contacting provider accounts.
- [x] Add a one-minute desktop schedule, manual check, history command, and completion event. Regenerate and verify the IPC bindings.
- [x] Add the Monitoring view. Test configured and empty history, trust gating, project-scoped event refresh, and failed manual checks.
- [x] Run Rust and frontend tests, strict Clippy, TypeScript checks, and the Windows debug desktop build.

## Verification

- Windows: 67 Rust tests, 20 frontend tests, TypeScript, strict Clippy, Rust formatting, and the debug desktop build passed.
- Native Windows smoke with an isolated database: manual loopback HTTP and process checks, scheduled history update in the open view, trust revocation, and cached history all passed.
- Chromium with mocked desktop IPC: keyboard navigation and all Monitoring controls worked; no horizontal overflow from 320 to 1536 px.

## Review Focus

- An untrusted project or a project whose trust was revoked must not start another check.
- Redirects, proxies, hostnames, and non-loopback addresses must not produce an outgoing request.
- Configuration and probe failures must not erase the existing history.
- Monitoring configuration, response bodies, and process arguments are not stored.
- Unavailable observations remain distinct from a confirmed unhealthy endpoint or missing process.
