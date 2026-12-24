# Native task-linked sessions design

Status: proposed execution design for the next native phase; no production implementation is claimed.

Update, 2026-12-23: consent is now stored per provider, and all consent given before that covers the simulation only. The desktop's simulation is no longer the in-process fake described below. It runs a local simulator that asks for each edit through a private MCP approval helper and can edit only a file in its own run folder. The in-process fake remains for tests.

## Intent and boundaries

Add task-linked simulated coding sessions, durable replayable activity and a human approval inbox inside DevPulse. Port useful behavior/tests, not Tsukuru's Go server. Existing tasks, roadmap and reminder behavior remain unchanged. Tsukuru stays runnable and untouched. Native simulation first; one real provider, history import and retirement each have later gates.

Use existing Rust core/adapter/Tauri boundaries and React typed desktop API. No new dependencies are needed for the simulation. No MCP session tools, transcripts, prompts, approval details or status are exposed. No remote pairing, mobile, provider router, autonomous prompts, bulk/always approvals, or Windows notification actions.

## Architecture and alternatives

Chosen direction from the conversation: native domain/service plus a provider port. A local sidecar was superseded. Porting the entire Go backend would duplicate routing/network/mobile concerns and obscure DevPulse ownership. Keep SQLite authoritative for history; provider truth is authoritative for whether a pending external action happened. A replayed history event never executes an action.

Reuse current foundations:
- `crates/devpulse-core/src/planning.rs`: task UUIDs and project/task ownership.
- `crates/devpulse-adapters/src/sqlite.rs` and `sqlite/planning.rs`: transactions, migrations and typed serialization.
- `src-tauri/src/runtime.rs`: AppState, per-project activity gate, post-commit window events.
- `src-tauri/src/commands.rs`: relocate/trust handlers already take the activity gate.
- `src-tauri/src/lib.rs`, `build.rs`, `capabilities/main.json`: three command registration surfaces.
- `src/views/ProjectPlan.tsx`, `src/App.tsx`, `src/desktop.ts`: task UI, global navigation, generated command wrapper.

## User experience

Simulation is prominently labeled and cannot execute tools, write project files, contact a provider, or consume AI credits.

```text
Plan / task: Prepare staging                     Task status: blocked
Coding sessions: Off   [Enable simulated sessions]
[Start simulated session] [Link local session]
Session: Awaiting approval (simulation) [Open activity]

Approvals
Project / task / session / run
SIMULATION — no command will execute
Action: Example file inspection
Resources: example.txt
[Approve once] [Deny]
```

Enabling requires current folder trust and separate session opt-in; enabling MCP sharing is unrelated. On start/resume the human reviews task, folder, provider mode and editable prompt. Limit prompt to 8,000 Unicode scalars, non-whitespace. A session may link to multiple tasks only within its project; initial start links exactly one. Linking never launches/resumes work. Task deletion removes links, not private session history. Explicit session stop is separate from deleting/completing a task.

Task status, session status and project health remain independent. Session states: `starting`, `running`, `awaiting_approval`, `idle`, `interrupted`, `failed`, `unknown`. Idle is not proof of success: run outcome is separately `none`, `succeeded`, `denied`, `cancelled`, `failed`, or `unknown`. Only explicit human edits complete tasks/milestones.

Project Sessions view lists saved sessions and paged activity. Global Approvals lists actionable requests across projects. Loading, blocked recovery, stale state, errors/retry and empty states are explicit. Keyboard navigation and return focus follow phase-one forms.

## Consent and race safety

Store separate project session grants with UUID generation and current root. Each new grant uses a fresh generation, including after off/on. Session commands carry grant generation and root captured from backend project registry, never arbitrary renderer paths. A migration trigger invalidates grants on changed root or trust revocation, even if repository is used outside desktop handlers.

Opt-in changes, trust revocation and relocation hold `AppState::lock_activity(project_id)`. Start/resume/reply/stop do not, so consent changes never wait for a provider call. Fixed lock order: activity gate, recovery lock (every command except stop), session turn, SQLite transaction. Commands take one turn per session; a waiting stop cuts short the provider call holding that turn, which is then recorded as uncertain. Stop does not wait for startup recovery. Do not hold a SQLite transaction over provider calls. Commit durable command intent first; immediately before provider dispatch revalidate current grant/root/task/session/run/request in the transaction that claims the command. Stop/cancel remains allowed after opt-out for a known owned session. Revocation invalidates generation and pending approvals before requesting provider stop; if stop fails, report uncertain/running work and prevent further control except stop. Never claim a revoked grant terminates an external process automatically.

Unknown/stale approvals cannot be approved. Approve once/deny decisions are serialized and keyed to permission identity plus run; no two winners. No auto-approval, persisted standing authorization or automatic approval redispatch after restart. A decision acknowledged by a provider is not run success.

## Persistence and replay

Migration `0009_native_sessions.sql` creates:
- `session_grants`: project FK, grant generation and approved root.
- `coding_sessions`: UUID/project FK, provider, external ID, captured root/generation, current run, revision and state/outcome projection.
- `task_session_links`: same-project composite FKs, cascading task links only.
- `session_commands`: operation UUID, scoped idempotency key, request fingerprint, session/run/grant, kind and durable state.
- `session_events`: AUTOINCREMENT sequence, UUID event ID, schema version, project/session/run IDs, operation/correlation/causation, backend UTC timestamp and typed payload.
- `session_approvals`: unique provider permission ID within session/run, revision and resolution.
- `session_log_identity`: single UUID for cursor reset detection.

Relational identity/revision/sequence columns plus bounded typed JSON payloads are acceptable; no need to normalize private prompt text. Append event and update projections in one transaction. Publish window invalidation only after commit. Append-only means no history rewriting; future privacy deletion is explicit and outside this slice. No automatic retention truncation or history compaction in this phase.

Wire sequence values use decimal strings to avoid JavaScript integer precision loss. Event IDs deduplicate provider redelivery; matching ID with different payload fails closed. Idempotency replay requires the identical request fingerprint; a reused key for another action returns conflict. Backend generates event/time/operation identities, except renderer may submit a UUID idempotency key retained across a lost response retry.

Read one session only, maximum 100 events per page, maximum 64 KiB serialized event, maximum 100 resources of 1,024 Unicode scalars each and action label maximum 200 scalars. Activity events (contract version 2) hold at most 8,000 characters of output text, 200 for a tool name or call ID, 1,024 for a tool target and 2,000 for an error. They never change a run's state, and an ended run cannot add any. Reject oversized input before persistence; untrusted provider payloads become bounded protocol errors without copying raw content into operational logs. Page responses have an `as_of_seq` high-water mark. Initial snapshot and first cursor share the same SQLite snapshot. Replay only `(after_seq, as_of_seq]`, then refresh high-water; do not mix a fresh snapshot with old live events. Cursor carries log ID, session ID and schema version. Mismatch/reset/ahead-of-log cursor returns `cursor_reset`; re-fetch snapshot, never relaunch. A global log naturally has gaps between events belonging to one session; neither the reducer nor pagination treats those gaps as data loss. Only cursor identity/version/ahead-of-log violations trigger reset. Never forward global raw events to the renderer.

## Durable commands and recovery

Command progression: `prepared` -> `dispatching` -> `acknowledged`; failures use `failed`, uncertain outcomes `unknown`, cancelled-before-dispatch `cancelled`. Mark dispatching durably before provider invocation. Provider acknowledgment and resulting activity are persisted together where available. There is no exactly-once external execution promise.

On backend startup session metadata/history reads may show the persisted state labeled recovering, but start/resume/reply controls and actionable approval claims are blocked until reconciliation completes. Recovery enumerates both unfinished commands and sessions that are active or have unresolved approvals, including sessions whose start command was already acknowledged. A separate provider session-truth query reconciles those sessions even when no pending command exists. Record append-only system recovery events and projection updates; never reconstruct fake-provider truth from the application log. Prepared commands not sent before crash are marked interrupted/cancelled and require explicit human retry. Dispatching commands query provider command/session/permission truth; unknown truth remains unknown. Never call start/resume/reply merely because history contains an unfinished command. Query failure preserves uncertainty rather than inventing idle/completion.

Default fake provider is process-local/non-durable: restart preserves activity but marks active runs interrupted and old approvals unavailable. Tests may retain a separate fake truth state across service recreation to model a durable provider. For durable pending approvals confirmed still unanswered after an interrupted reply, preserve visibility but require a fresh explicit human decision and operation key. Missing process-local permission requests are never resurrected as actionable.

Close-to-tray keeps supervision active. Explicit Quit asks the user to stop active work first; the fake can stop immediately. No detached real-provider lifecycle is supported by this slice. Missing folders do not erase history; a moved root cannot silently resume a historical session.

## Fake provider contract

Equivalent fake behavior: start/resume emits running then one approval request; approve once emits resolved then idle/succeeded; deny emits resolved then idle/denied; stop emits interrupted/cancelled. Every action/event is explicitly simulated. Scriptable test fixture supports duplicate/out-of-order event delivery, permission resolved elsewhere, query failure, create failure before/after an external identity exists, lost responses, capability/permission durability switches and recorded calls. Test configuration is not exposed as production mutation commands. No shell execution exists in the fake.

## Later phases and retirement gates

1. Native log/fake, linked task UI, approvals, restart/replay gates in this plan.
2. One real provider, recommended Claude only after verifying installed CLI version, documented launch/resume/approval protocol, process cleanup, permission boundaries and licensing. No guessed flags or bypass-permission options. Real provider opt-in is separate from simulation consent. Native simulation acceptance is not permission to launch against user projects.
3. Versioned selective history export/read-only import with provenance, preview project mapping, duplicate-safe import and counts. Exclude credentials; transcripts explicit opt-in. Imported commands/approvals are historical, never executable. Take consistent backup and prove restore before migration.
4. Retirement only after required workflows pass real-provider parity and crash/approval tests, history is recoverable, pilot accepted, and Kirk explicitly authorizes retirement. Never uninstall/delete Tsukuru implicitly; preserve rollback. Tsukuru remains runnable throughout.

## Verification limits

Current source mapping is verified read-only. These are proposed new interfaces, not existing features. Installed real-provider protocol, compatible CLI behavior and migration/export completeness are not verified. No provider or tests were launched while preparing this document. Receipt reviews remain disabled/unmanaged; no review approval is claimed.
