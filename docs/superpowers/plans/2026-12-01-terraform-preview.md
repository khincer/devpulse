# Terraform Preview Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans.

**Goal:** Let users request a Terraform preview for a trusted project and view a history of sanitized outcomes.

**Architecture:** The native host asks for confirmation and dispatches the repository root, never user arguments, to the core trust-gated service. A bounded Windows adapter runs only Terraform plan and extracts summary counts. SQLite and React receive typed metadata, not raw output.

**Tech stack:** Rust, Windows process APIs, Terraform machine-readable UI, SQLite, Tauri Specta, React.

**Scope:** Manual preview; no automatic schedule, init, state commands, apply, destroy, saved plan, arbitrary CLI arguments, or HCP remote runs.

## Tasks

- [x] Implement the project service and additive migration for bounded preview history. Test trust, revocation, and preservation of existing SQLite data.
- [x] Implement the fixed Terraform runner and JSON summary parser. Test exit 0 and 2, unsupported backends, overrides, output bounds, and process-tree cleanup.
- [x] Wire native confirmation, guarded execution, history, and generated bindings. Test that no write command is exposed.
- [x] Add the Terraform view and test history, trust, confirmation cancellation, and preview outcomes.
- [x] Verify Rust, frontend, and native Windows build and exercise a local fixture using Terraform's built-in provider only.

## Verification

- Windows: 80 Rust tests, 28 frontend tests, strict Clippy, TypeScript, Rust formatting, and the debug desktop build passed.
- Native Windows smoke with isolated SQLite and Terraform 1.17: cancel saved no row; a confirmed preview proposed one addition, ignored an inherited destroy-mode argument override, and saved counts without a plan or state file. An untrusted project could not request a preview.
- Chromium with mocked desktop IPC: keyboard controls worked and layout had no horizontal overflow from 320 to 1536 px.
