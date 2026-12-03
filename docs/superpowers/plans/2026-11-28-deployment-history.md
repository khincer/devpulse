# Devpulse Phase 2 Deployment History

> **For agentic workers:** Verify each slice with fixtures before running a live provider check.

**Goal:** Read deployment history from GitHub, Vercel, Railway, and AWS in one project timeline.

**Architecture:** The core authorizes refreshes and merges successful provider results into SQLite. Adapters resolve exact project scopes and invoke a fixed list of read-only CLI operations. Tauri exposes project IDs and a closed provider enum, not shell commands, credentials, or provider arguments.

**Spec:** Devpulse v2, Phase 2.

## Provider scope

- GitHub: a GitHub.com origin, Actions workflow runs, and GitHub deployment records.
- Vercel: the project and organization in the local Vercel link file.
- Railway: the locally linked project, environment, and service.
- AWS: explicit profile/region and CloudFormation or ECS targets in project configuration. No AWS account-wide scan.

## Slices

- [x] Extend the core provider and persistence ports; test trust, isolation, deduplication, and retained cache on failure.
- [x] Add bounded CLI execution and fixture-normalized GitHub history.
- [x] Add Vercel, Railway, and AWS fixture coverage without contacting authenticated accounts.
- [x] Connect typed Tauri commands and a filtered timeline with details and per-provider errors.
- [x] Run Windows workspace tests, strict Clippy, frontend checks, and a native build.

Refresh is manual. Existing history remains readable after trust is revoked. Terraform, deployment triggers, arbitrary commands, and provider authentication setup are outside Phase 2.

## Verification

On Windows, 52 Rust tests, 13 frontend tests, strict Clippy, TypeScript, and the native debug build passed. The desktop executable upgraded a copy of a Phase 1 database to migration 3 without losing its project. All four providers were checked with fixtures; live authenticated refresh and native timeline click-through remain manual checks.
