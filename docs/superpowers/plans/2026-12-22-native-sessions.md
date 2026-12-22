# Native Sessions Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add harmless native simulated task-linked sessions, replayable activity, restart recovery and explicit human approvals.

**Architecture:** Core session state/service and provider port; SQLite command/event store with transactional projections; independent fake-provider truth; typed local desktop commands and React views. No sidecar or Go backend port.

**Tech Stack:** Existing Rust, async-trait, serde, chrono, UUID, SQLx/SQLite, Tokio, Tauri/Specta and React/TanStack Query/Vitest; no new dependency for simulation.

**Spec:** `docs/superpowers/specs/2026-12-22-native-sessions-design.md`

## Global Constraints

- Tsukuru stays runnable and untouched. Native fake first; real provider, history migration and retirement are later gated work.
- No new MCP session tools/content, remote pairing, mobile, bulk/always approvals or Windows notification approval actions.
- Prompts: non-whitespace and at most 8,000 Unicode scalars. Events: at most 64 KiB serialized. Action label: 200 scalars. Resources: at most 100, each at most 1,024 scalars. Pages: at most 100 events.
- Session/task/project status remain separate; idle is not proof of success.
- Controls require trust plus separate grant generation/root revalidation; history reads remain local and available after opt-out.
- No automatic launch/resume/reply from event replay or recovery; uncertain outcomes remain unknown.
- Keep all phase-one/pre-existing dirty changes. No branch, commit, install, deployment, live sessions or user data mutation without a separate request.
- Receipt reviews disabled/unmanaged; no reviewer actors or fabricated approval. UI/artifacts English.

## Review Focus

1. Revocation/move during a queued approval must prevent dispatch under stale consent (Tasks 2, 4).
2. Crash after provider action but before acknowledgment must not repeat actions (Task 3).
3. Event sequence numbers beyond JS safe integers and reset cursors must not corrupt history (Tasks 1, 5).
4. A provider permission ID reused for a new run must not resolve the old approval (Tasks 1, 3).
5. Deleting a task or switching projects must not erase history or expose another project's private activity (Tasks 1, 5).

## Contract

Create `crates/devpulse-core/src/sessions.rs` for serializable/Specta models and validation; `session_service.rs` for behavior. Export from core lib without expanding ProjectRepository/PlanningRepository.

Models use UUID identities, UTC timestamp strings, decimal string wire sequences and snake_case enums:
- `SessionState` and `RunOutcome`: exact values in spec.
- `SessionGrant { project_id: Uuid, generation: Uuid, root: String }`; absence means off.
- `CodingSession { id, project_id, run_id: Uuid, provider: String, external_id: Option<String>, root: String, grant_generation: Uuid, revision: i32, state: SessionState, outcome: RunOutcome }`.
- `SessionApproval { id, project_id, session_id, run_id: Uuid, revision: i32, provider_request_id: String, action: String, resources: Vec<String>, state: ApprovalState }`; states pending/resolved/unavailable.
- `Decision`: Once, Reject. `CommandState`: Prepared, Dispatching, Acknowledged, Failed, Unknown, Cancelled.
- `SessionOperation { id, project_id, session_id, run_id, grant_generation: Uuid, key: Uuid, kind: CommandKind, state: CommandState }`.
- `CommandKind`: Start {prompt:String}, Resume {prompt:String}, Reply {approval_id:Uuid, expected_revision:i32, decision:Decision}, Stop.
- `SessionEvent { id, project_id, session_id, run_id: Uuid, seq: String, schema_version: u16, operation_id: Option<Uuid>, causation_id: Option<Uuid>, occurred_at: String, payload: SessionEventPayload }`.
- Typed payload variants SessionCreated, StateChanged {state,outcome}, ApprovalAsked {approval}, ApprovalResolved {approval_id,decision}, CommandChanged {operation_id,state}, RecoveryBlocked {code:String}. Never arbitrary JSON in the renderer-facing type.
- `SessionCursor { log_id: Uuid, session_id: Uuid, schema_version: u16, after_seq: String, as_of_seq: String }`.
- `SessionSnapshot { session: CodingSession, approvals: Vec<SessionApproval>, cursor: SessionCursor }`; `SessionPage { events: Vec<SessionEvent>, cursor: SessionCursor, has_more: bool }`.
- `SessionError`: NotFound, NotTrusted, ConsentRequired, Conflict, InvalidInput, Unavailable, CursorReset, Recovering, Storage.

Ports (async, Result<T,SessionError>, Send+Sync):
- `SessionRepository::grant(project_id) -> Option<SessionGrant>`; `set_grant(project_id, enabled:bool, expected_root:String) -> Option<SessionGrant>`.
- `list_sessions(project_id, task_id:Option<Uuid>) -> Vec<CodingSession>`; `link_task(project_id,task_id,session_id) -> ()`.
- `prepare(project_id, session_id:Option<Uuid>, task_id:Option<Uuid>, key:Uuid, generation:Uuid, kind:CommandKind, now:String) -> SessionOperation` (backend derives new session/run IDs; idempotent identical fingerprint only).
- `mark_dispatching(operation_id:Uuid) -> ()` validates current grant/root/run in the same transaction.
- `apply(operation_id:Uuid, events:Vec<ProviderEvent>, now:String) -> ()` atomically appends deduplicated history and projections; validates bounded payloads.
- `mark_uncertain(operation_id:Uuid, now:String) -> ()`; `pending_operations() -> Vec<SessionOperation>`.
- `recovery_sessions() -> Vec<CodingSession>` enumerates active sessions or sessions with unresolved approvals even if every command is acknowledged. `reconcile_session(session_id:Uuid, truth:ProviderTruth, now:String) -> ()` appends system recovery events and updates session/approval projections transactionally; no old operation is dispatched.
- `snapshot(project_id,session_id) -> SessionSnapshot`; `page(project_id,cursor:SessionCursor,limit:u32) -> SessionPage`; `list_approvals() -> Vec<SessionApproval>`.

`ProviderEvent { id:Uuid, session_id:Uuid, run_id:Uuid, payload:SessionEventPayload }`. The service supplies timestamp/sequence. `ProviderTruth { status: TruthStatus, events: Vec<ProviderEvent> }`; TruthStatus NotDispatched, Applied, Unknown, PermissionUnavailable.

`SessionProvider` methods: `dispatch(operation:SessionOperation, session:CodingSession) -> Vec<ProviderEvent>`; `inspect(operation:SessionOperation, session:CodingSession) -> ProviderTruth`; `inspect_session(session:CodingSession) -> ProviderTruth` for active state and unresolved permissions independent of pending commands. Each returns Result and has a finite service timeout (5 seconds for simulation); capability `permissions_durable() -> bool`. A stop command is allowed after revocation; other dispatch never is.

`SessionService<R,P>` methods: `execute(project_id:Uuid, task_id:Option<Uuid>, session_id:Option<Uuid>, key:Uuid, kind:CommandKind, now:String) -> CodingSession`; `recover(now:String) -> ()`. Start requires task_id, no session_id; other actions require session_id. Desktop serializes by project activity gate; service serializes commands per session. Do not execute provider calls while a SQL transaction is open. All renderer actions below go through service, never repository mark/apply operations.

## Task 1: Durable model, log and grant storage

**Files:** Create core `src/sessions.rs`, `tests/sessions.rs`; adapters `migrations/0009_native_sessions.sql`, `src/sqlite/sessions.rs`, `tests/native_sessions.rs`. Modify both module-export files, existing schema-list assertion in `adapters/tests/phase_one.rs`.

**Interfaces:** Produce models/SessionRepository above on SqliteProjectRepository. Composite project/session/task FKs; grant invalidation triggers; unique event ID, operation key/request fingerprint and session/run/provider-request identity. Store log UUID and AUTOINCREMENT sequence.

- [ ] Write validation tests for exact bounds, empty prompt/action, oversize event, malformed cursor and decimal sequences above 2^53.
- [ ] Run `cargo test -p devpulse-core --test sessions`; expected failure for missing models/validation. Implement types/validation and rerun green.
- [ ] Write storage tests: migration from0008 preserves plans/inbox, fresh grant generation each off/on, root/trust invalidation, foreign task/session rejects, task deletion unlinks but retains session, event duplicate/conflicting payload, identical key replay versus changed fingerprint, same permission ID on different runs, snapshot high-water/page bound/reset/log identity.
- [ ] Run `cargo test -p devpulse-adapters --test native_sessions`; expected failure for absent storage. Implement transactionally and rerun green. Use decimal cursor parsing only in backend, BigInt comparison in UI later. Paging schema version is1; mismatch returns CursorReset.

## Task 2: Harmless equivalent fake and explicit command execution

**Files:** Create core `src/session_service.rs`; adapters `src/fake_sessions.rs`, `tests/fake_sessions.rs`, `tests/session_commands.rs`; export modules.

**Interfaces:** Produce provider and service contract above. Fake holds an independent mutex-protected truth ledger keyed by operation UUID, with separately applied effects and configurable inspection failures. A new service instance may share that provider state in tests. Do not infer provider truth by reading the DevPulse activity log.

- [ ] Write failing tests asserting start emits running/approval; once -> idle/succeeded; reject -> idle/denied; stop -> interrupted/cancelled; recorded action count remains0 for filesystem/process/network execution. Tests drive actual service/repository/fake, not only mock call counts.
- [ ] Run `cargo test -p devpulse-adapters --test fake_sessions --test session_commands`; expect missing behavior failures.
- [ ] Implement fake default non-durable permissions plus scripted test fixture. Service prepares intent, claims dispatch durably, revalidates consent, calls fake with timeout, persists events then returns current snapshot. Lost acknowledgment leaves operation unknown; no blind retry with new key.
- [ ] Add two concurrent replies to one permission: one provider effect/one winner, stale revision/run fails. Add queued command vs root/grant changes, cancellation before dispatch, task/session/project states unchanged by each other's mutations.
- [ ] Rerun focused tests green.

## Task 3: Crash recovery and replay correctness

**Files:** Extend core service; create adapters `tests/session_recovery.rs`.

**Interfaces:** `recover` processes pending operations with inspect and also every recovery_sessions() entry with inspect_session; apply session truth through reconcile_session. It never calls provider dispatch. Startup remains Recovering until pass ends; failed truth queries mark affected session unknown, not global fake success.

- [ ] Write crash-boundary tests: after prepare, after dispatching, after independent provider effect, before apply commit, after commit/before window event. Assert no provider action is repeated and replayed projections equal a fresh snapshot.
- [ ] Add acknowledged start awaiting approval, no pending commands, service/provider restart: history preserved, session interrupted and non-durable approval unavailable, zero dispatch calls. Test metadata/history reads labeled recovering and reply disabled until reconciliation completes.
- [ ] Add durable unanswered approval requires a fresh explicit reply; non-durable restarted approval is unavailable. Add external resolution, missing session, failed truth query, duplicate/out-of-order event IDs and log-reset/ahead cursor.
- [ ] Run `cargo test -p devpulse-adapters --test session_recovery`; observe failures, implement minimal recovery, then all session tests green. Persist uncertainty; do not fabricate idle/outcome from absent data.

## Task 4: Desktop opt-in, commands and startup gates

**Files:** Create `src-tauri/src/coding_sessions.rs`, `session_runtime.rs`, `tests/session_acl.rs`, `tests/session_lifecycle.rs`; modify runtime/lib/commands/build/main capability, bindings test, generated bindings.ts and desktop.ts.

**Interfaces:** Renderer commands: get_session_grant(project_id), set_session_enabled(project_id,enabled), list_coding_sessions(project_id,task_id), link_task_session(project_id,task_id,session_id), start_simulated_session(project_id,task_id,key,prompt), resume_simulated_session(project_id,session_id,key,prompt), stop_coding_session(project_id,session_id,key), get_session_snapshot(project_id,session_id), get_session_events(project_id,cursor,limit), list_session_approvals(), reply_session_approval(project_id,session_id,approval_id,expected_revision,key,decision). Backend creates timestamps and maps grant/root; no user cwd or provider executable parameter. Event `SessionsChanged { project_id: Option<Uuid> }` is invalidation only.

- [ ] Write failing ACL/exactbindings tests: all renderer commands registered in runtime/build/capability; internal prepare/apply/dispatch not exposed; existing MCP tools unchanged.
- [ ] Write lifecycle tests: startup blocks commands through recovery; same activity gate serializes move/revoke/opt-in/dispatch; revocation invalidates requests before stop and reports uncertain stop honestly. No new lock inverse. Quit refuses active work until explicit stop; tray close does not stop work.
- [ ] Run `cargo test -p devpulse-desktop --test session_acl --test session_lifecycle --test bindings`; observe expected failures.
- [ ] Implement command/service wiring and activity locks. Add recovery initialization after repository open and before enabling controls; a default fake rebuild marks non-durable live approvals unavailable. Emit after commits and use redacted operation logs only.
- [ ] Generate `cargo run -p devpulse-desktop -- --export-bindings`, export serialized aliases through desktop.ts and rerun tests/typecheck green.

## Task 5: Task-linked simulation, activity and approval UI

**Files:** Create `src/views/TaskSessions.tsx`, `CodingSessions.tsx`, `ApprovalInbox.tsx`, `sessionReplay.ts` with matching `.test.tsx` files and scoped CSS; modify ProjectPlan.tsx, App.tsx, desktop mocks in existing tests, README.md.

**Interfaces:** `TaskSessions({projectId,taskId})`; `CodingSessions({projectId,sessionId?})`; `ApprovalInbox({onOpenSession:(projectId:string,sessionId:string)=>void})`. Query keys sessions/project/task, session-snapshot/project/session, session-events/log/session/cursor, session-approvals. `reduceSessionEvents(snapshot:SessionSnapshot,events:SessionEvent[]) -> SessionSnapshot` validates identity/version, BigInt seq monotonicity and dedups old rows.

- [ ] Write failing tests for explicit simulation labeling/opt-in/trust, editable prompt review, duplicate-click prevention and retry retaining UUID key, task link isolation, no automatic task completion, metadata-only state badge, recover/unknown errors, activity pagination/reconnect/reset, stale requests and once/reject only.
- [ ] Add focus return after save/reply, drafts retained on failure/project-switch reset; unmount/reconnect disposes listener; event during initial read cancels old query before invalidate; overflow-sized sequence handled exactly. Global sequence gaps from other sessions are accepted; only matching-session rows within page high-water are reduced.
- [ ] Run `pnpm test src/views/TaskSessions.test.tsx src/views/CodingSessions.test.tsx src/views/ApprovalInbox.test.tsx src/views/sessionReplay.test.tsx`; expected failures for missing feature. Implement following spec sketch without changing project health.
- [ ] Add Sessions project tab/global Approvals entry; do not call new provider on mount, link or replay. Re-fetch approval truth before enabling reply after reconnect. Full `pnpm typecheck`, `pnpm test`, `pnpm build` green.

## Acceptance and later gates

- [ ] Run `cargo +stable fmt --all --check`, `cargo +stable test --locked --workspace`, `cargo +stable clippy --locked --workspace --all-targets -- -D warnings`, `pnpm tauri build --debug --no-bundle`; report actual pre-existing Terraform lint failures separately, never suppress globally.
- [ ] Exercise isolated test data only; verify no session data in MCP responses/logs and no fake project filesystem/network/process effect. Do not launch normal user database/provider for a smoke test.
- [ ] Record commands/results and final scoped diff. No commits/branches/install/deploy. Keep Tsukuru runnable.
- [ ] Real Claude provider requires installed protocol/version and consent/restart/cancel capability proof before implementation; no guessed flags or permission bypass.
- [ ] History export/import requires versioned preview/provenance/count reconciliation, no credentials, transcript opt-in, repeat-import idempotency and backup/restore gate. Imported commands never dispatch.
- [ ] Retirement remains separate: real-provider workflow parity, crash/approval safety, recoverable history, accepted pilot, explicit Kirk authorization and rollback. None is achieved by this plan alone.

## Self-review

Interfaces consistently use UUID operation/run/grant identities; decimal sequences cross IPC. Shared activity gate matches existing desktop move/revoke handlers. Grant triggers defend direct repository changes, while runtime gate closes check-to-dispatch races. Fake independent truth preserves uncertain-outcome tests. All five review-focus cases have explicit test owners. Source files are proposed creations, not claims of existing implementation. No production edits or tests executed during authoring; handoff review required before implementation.

## Execution checkpoint — implementation in progress

The user approved this plan with `proceed`. Native simulation source, migration, desktop commands/bindings, and session/approval UI have been added; **the phase is not accepted or fully verified**.

- Main independently ran `cargo +stable test --locked -p devpulse-adapters --test native_session_boundaries`: five tests passed (separate consent, idempotent start, approval session ownership/task independence, task deletion/history preservation, renewed grant generation).
- Frontend worker reported focused simulation/approval tests passing before the interruption; full final typecheck/build and cross-layer verification are outstanding. New `SessionInteractions.test.tsx` has not run.
- Test execution was interrupted by the automatic approval service's usage limit. This was not an unsafe-action rejection. Do not bypass the approval service; resume verification when access is restored.
- Ruling: the core service currently uses one global command gate for the simulation, in addition to desktop per-project activity gates. This trades parallelism for simpler simulation safety; revisit before real providers.
- Remaining acceptance work includes loss-of-response approval key retention, integrating and exercising replay reduction in the activity view, complete prepared/dispatch/acknowledged crash-boundary tests, scripted fake-provider failures/durability, migration-from-0008 and payload bounds tests, runtime move/revoke/quit tests, full formatting/lint/tests/build.
- Specifically examine recovery of non-durable dispatching/unknown commands: an interrupted old run must not remain pending and later alter a resumed run during a subsequent recovery pass.
- Do not install or run this unfinished phase against normal user data. Real providers, history migration, MCP expansion, and Tsukuru retirement remain excluded.

## Execution record — simulation phase finished, 2026-12-22

This supersedes the checkpoint above. Tasks 1–5 are implemented and pass automated checks. The app was not launched, so the UI has not been checked by hand.

Defects found and fixed, each covered by a test in `session_commands.rs`, `session_recovery.rs` or the matching view test:

- Stopping a session left its approval actionable; approving it turned a cancelled run into a successful one.
- Stopping a finished session overwrote its outcome.
- An interrupted old command could alter a later resumed run. Superseded commands now settle without touching the new run.
- An unsent stop or reply was recovered as a cancelled run.
- One session with bad provider data aborted recovery for all sessions, and a recovery failure stopped the app from opening. Controls now stay blocked and recovery is retried on the next session request.
- Invalid provider output left a command stuck in `dispatching`; it is now `unknown`.
- Revoking consent rewrote already resolved approvals as unavailable.
- Deleting a project left its prompts in `session_commands`; the table now cascades from its session.
- Lost-response approval keys, stuck stop/resume keys, disabled activity loading, and unused replay reduction in the UI.

Rulings:

- `0009_native_sessions.sql` was edited in place because it is unreleased; the installed database was at migration 7. A development database that already ran the earlier `0009` must be recreated.
- `NotDispatched` is trusted only from providers with durable permissions; a process-local provider also forgets actions it did perform.
- Claiming a reply bumps the approval revision without an event, so replay does not reproduce approval revisions. The UI refetches before replying.
- `dispatching` is stored on the command but not written to the activity log.
- The global command gate remains; revisit before real providers.

Verification: frontend typecheck, 31 files / 196 tests and production build; 227 Rust tests; formatting; desktop debug build without bundling. Strict workspace Clippy passes; the three existing warnings in `terraform_discovery_windows.rs` were fixed afterwards without changing behavior.

Not covered: the five-second provider timeout has no test, the "Open activity" path is tested only at the component level, and no independent review was run (this plan excludes reviewer actors). Real providers, history migration, MCP exposure and Tsukuru retirement remain gated.
