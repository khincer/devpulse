# Live Claude Code Sessions Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Status on 2026-12-30:** Tasks 0 to 12 and the offline part of Task 13 are implemented on `feat/live-claude-sessions`, with the gate closed (`LIVE_CLAUDE` is false). The live steps of Task 13 and all of Task 14 have not been done, and both need Kirk's approval. What differs from the text below is listed in [Changes during implementation](#changes-during-implementation). Results are in the [evidence file](evidence/live-claude-sessions.md).

**Goal:** Start, follow, approve, continue and stop real Claude Code sessions from Devpulse, using the user's own signed-in CLI, while the simulator keeps working.

**Architecture:** One supervised `claude.exe -p` process per turn, continued with `--resume`. Rust owns the process, identity, permissions and history. Each permission request goes from Claude to the existing `devpulse-approvals` MCP helper, over a private pipe, to the existing approval inbox. The simulator and Claude share one supervisor and differ only in an adapter.

**Tech stack:** Existing Rust/Tauri 2, tokio, rmcp, sqlx/SQLite, React 19, TanStack Query. No new crates or npm packages; three extra `windows-sys` features.

**Spec:** [Claude provider design](../specs/2026-12-23-claude-provider-design.md), [MCP-first decision](2026-12-23-claude-mcp-first-sdk-follow-on.md) and [native sessions design](../specs/2026-12-22-native-sessions-design.md). Where they disagree with this plan, this plan is newer. The changes are listed in [Decisions](#decisions).

## Global Constraints

- MCP-first through the documented CLI. No Agent SDK, sidecar, new backend service, `--permission-prompt-tool stdio` or `--input-format stream-json`.
- Never pass `--dangerously-skip-permissions`, `--allow-dangerously-skip-permissions`, `acceptEdits`, `auto`, `bypassPermissions`, any allow rule, `--allow-account-switch` or `updatedPermissions`.
- Use the existing Claude Code login. Never read, store, log or relay a credential. Never fall back to an API key.
- The frontend never supplies an executable, folder, argument or environment value. It sends IDs, a provider name, a prompt and a decision.
- Every doubt about an approval is a denial. Every doubt about an outcome is `unknown`, never success.
- The public `devpulse-mcp` tools stay read-only and never expose sessions, prompts or approvals.
- Automated tests never use a real account or a network. Live checks use disposable folders and need Kirk's approval first.
- Work in a new worktree at `D:/projects/devpulse-worktrees/live-claude`, cut from `origin/main` (`a66dd82` or later). Leave the existing worktrees and `.atl/` alone.
- Conventional commits with no AI attribution. Artifacts in English. If a container is ever needed, use Kiri; this plan needs none.
- Every task ends with `cargo +stable fmt --all --check` and `cargo +stable clippy --locked --workspace --all-targets -- -D warnings`. Tasks that touch `src/` also run `pnpm typecheck` and `pnpm test`.

## Review Focus

Inputs most likely to hurt a person that the brief does not name. Each has a test in the task shown.

1. The target file changes while the approval is on screen: the approval is withdrawn, not applied to different text (Task 8).
2. Claude Code updates itself between two runs: the next run is refused with an explanation, and nothing launches (Task 5).
3. An API error or usage limit ends a turn: the session shows the reason and can still be continued (Task 3).
4. The prompt starts with `/`, such as `/init`: no command runs, and the user sees why (Task 6).
5. One output line is very large, such as a 200 KB file write: the run continues and memory stays bounded (Task 3).

---

## 1. Current state

### Git

Checked after `git fetch` on 2026-12-29.

| Item | State |
|---|---|
| Local `main` | 11 commits behind `origin/main`, 0 ahead. Not changed |
| Current branch `ci/faster-runs` | Merged. Its files are identical to `origin/main`; only two merge commits are missing |
| Uncommitted | `.atl/` (untracked) and this plan |
| Worktrees | Five including the main checkout. None has changes to tracked files; the Codex worktree has its own untracked `.atl/` |
| Session branches | `feat/simulated-mcp-approvals` and `feat/session-stop-locks` are merged |
| Unmerged | `feat/plan-board-roadmap` (1 commit) touches migration `0011`. Check migration numbers again before creating `0012` |

**Test baseline** on `0785b56`, 2026-12-29: `pnpm typecheck` and `pnpm test` pass. `cargo test --locked --workspace` has 354 passed, 0 failed and 2 ignored.

### What already works for a live provider

The earlier design's steps 1, 2, 4, 5, 6 and 8 are merged.

| Capability | Source |
|---|---|
| Durable commands, one turn per session, immediate Stop, startup recovery | `crates/devpulse-core/src/session_service.rs` |
| Events a run reports by itself, stored in order and only for the current run | `SessionRepository::ingest`, `crates/devpulse-adapters/src/sqlite/sessions.rs:625` |
| Consent per provider, already including `Claude` | Migration `0010`, `SessionProviderKind` in `crates/devpulse-core/src/sessions.rs` |
| Conversation UUID saved before launch | `prepare`, `crates/devpulse-adapters/src/sqlite/sessions.rs:405` |
| Private per-run pipe with confirmed delivery of each answer | `src-tauri/src/approval_ipc.rs` |
| MCP permission helper that fails closed | `src-tauri/src/approval_mcp.rs`, `src-tauri/src/bin/devpulse-approvals.rs` |
| Job Object that ends the process tree, including after a crash | `src-tauri/src/process_job.rs` |
| `stream-json` to stored activity | `src-tauri/src/run_stream.rs` |
| Conversation, approvals and session list | `src/views/Conversation.tsx`, `ApprovalInbox.tsx`, `CodingSessions.tsx`, `TaskSessions.tsx` |

### What is simulated

- The provider: `src-tauri/src/simulated_provider.rs` and `src-tauri/src/bin/devpulse-simulated-provider.rs`. It is also where all supervision lives.
- Non-Windows systems and core tests use the in-process `crates/devpulse-adapters/src/fake_sessions.rs`.
- `AppState` names one provider type (`src-tauri/src/runtime.rs`). The start, resume and consent commands are simulation-only (`src-tauri/src/coding_sessions.rs`).

### What would break with real Claude today

| Problem | Evidence | Fixed in |
|---|---|---|
| Every edit would be denied: only relative paths are accepted, and Claude sends absolute ones | `approval_request.rs`, `is_plain_relative`; E5 below | Task 7 |
| Most real edits exceed the 1,024-character display limit | `approval_request.rs`, `LINE_LIMIT` | Task 7 |
| A run ends as unknown after 256 KiB of output, and reading a few files exceeds that | `simulated_provider.rs`, `OUTPUT_LIMIT` | Task 3 |
| A process can start children before it joins the job | `simulated_provider.rs`, `spawn` assigns after launch. The simulator waits for its input, but Claude does not | Task 1 |
| A failed turn can never be continued | `prepare` resumes only `idle` and `interrupted` | Task 3 |
| Errors printed to stderr are lost | `command()` sends stderr to null | Task 3 |
| Text appears only when a whole block is complete | `run_stream.rs` ignores `stream_event` | Tasks 3 and 11 |

## 2. Verified CLI and MCP behavior

Installed: `C:\Users\Usuario\.local\bin\claude.exe`, version **2.1.350**, a native executable with a valid signature from Anthropic, PBC.

**How it was tested.** The real binary ran against a mock API on `127.0.0.1`, with a dummy key, an empty fake home folder and disposable projects. No account, model, network service or paid usage was involved. This proves what the CLI does around a model. It does not prove anything about a signed-in subscription; Task 13 covers that. The scripts are scratch files, and Task 0 rebuilds them in the repository.

Launch profile under test, called **the profile** below:

```text
claude.exe -p --output-format stream-json --verbose --include-partial-messages
  --session-id <uuid> | --resume <uuid>
  --restricted --strict-mcp-config --disable-slash-commands --no-chrome
  --permission-mode manual --tools "Read,Glob,Grep,Edit,Write"
  --disallowedTools "mcp__*"
  --settings <run folder>\settings.json     (deny rules only)
  --mcp-config <run folder>\mcp.json
  --permission-prompt-tool mcp__devpulse_approvals__decide
  --max-budget-usd 5.00
```

The prompt goes through stdin, which is then closed. All flags are in the installed help. `--include-partial-messages` and `--max-budget-usd` were each tested with a smaller flag set, so Task 0 must run the exact full combination.

| # | Finding | Result |
|---|---|---|
| E1 | Planted hooks (project, local and user), `.mcp.json` and user MCP servers | Default launch ran them: 11 marker files. The profile ran **none** |
| E2 | Allow rules planted in project, local and user settings | Ignored under the profile; edits still asked |
| E3 | `CLAUDE.md` | A parent-folder file loaded by default and not under `--restricted`. **Partly unproven:** the project's own file did not load even by default, so its absence proves nothing |
| E4 | `core.fsmonitor` command planted in `.git/config` | Not run by the CLI, but run by a plain `git status` |
| E5 | Input of the permission tool (not documented) | Exactly `tool_name`, `input`, `tool_use_id`. `Edit` input: absolute `file_path`, `old_string`, `new_string`, `replace_all`. A 200,000-character write arrived complete |
| E6 | Reply | `{"behavior":"allow"}` applies the edit once. `deny` changes nothing. An invalid reply is a denial |
| E7 | Helper dies while asked | No change. **The run still ends as `success` with exit code 0** and reports no denial |
| E8 | Helper missing at start | Every tool call fails, exit code 1, no `result` line |
| E9 | Two edits in one message | Asked one after the other, each with its own ID |
| E10 | Read, Glob, Grep and Write outside the folder: absolute, `..`, junction | All refused before any approval |
| E11 | Folder replaced by a junction while approval waits | The CLI noticed and refused the write |
| E12 | File text changed while approval waits | **The edit was applied to the changed file** |
| E13 | Hard link to a file outside | **Readable** by Read and Grep. Editing it replaced the link; the outside file did not change |
| E14 | `.env` in the project | **Read without asking.** A deny rule in `--settings` blocked Read and Grep |
| E15 | Write to `.git/hooks/pre-commit` and `.claude/` | Asked, and written if allowed |
| E16 | `--resume` | Same ID, earlier messages kept, only the new prompt sent |
| E17 | Killed while approval waits, then resumed | The old edit was not repeated or asked again. Claude is told its outcome is unknown |
| E18 | `--session-id` used twice; `--resume` with an unknown ID | Both exit with code 1 and a clear message |
| E19 | Not signed in | `result` with `subtype: "success"`, `is_error: true`, `api_error: "no_credential"`; exit code 1 |
| E20 | Budget reached | `error_max_budget_usd`, exit code 1 |
| E21 | `claude auth status` | Exit code 0 or 1. JSON includes `loggedIn` and `authMethod`, but also email and organization |
| E22 | `--safe-mode` | Also removes the approval server. **Do not use it** |
| E23 | Prompt `/init now` under the profile | Not sent to a model. Result: "/init isn't available in this environment." |

From the official documentation, read on 2026-12-29:

- `-p` always uses `ANTHROPIC_API_KEY` when it is present, before a subscription login ([environment variables](https://code.claude.com/docs/en/env-vars), [authentication](https://code.claude.com/docs/en/authentication)).
- With `--strict-mcp-config`, the built-in `claude-artifacts` server can still load ([CLI reference](https://code.claude.com/docs/en/cli-reference)). It did not appear in the mock runs, which had no login.
- The Bash sandbox is not supported on native Windows ([setup](https://code.claude.com/docs/en/setup)).
- Transcripts are plain text under the Claude configuration folder and are removed after 30 days by default ([Claude directory](https://code.claude.com/docs/en/claude-directory)).
- The stdin message format is documented for the SDK, not for the CLI. Windows signal behavior is not documented.
- Third-party developers may not offer claude.ai login or handle its credentials. An end user may sign in to the unmodified binary with their own subscription ([legal](https://code.claude.com/docs/en/legal-and-compliance)). This is a reading, not legal advice.

### Go or no-go

| Question | Answer |
|---|---|
| Build Tasks 0–12 | **Go**, once this plan is approved |
| Open the live gate | **No-go** until Tasks 13 and 14 pass |
| Offer this to other people | **No-go** until the terms are confirmed (decision D6) |

## 3. Design

### Components

```mermaid
flowchart TB
  UI["React: Sessions, Approvals, Plan"] <-->|"Tauri commands and events"| CMD["coding_sessions.rs"]
  CMD --> HUB["session_hub.rs<br/>picks the service by stored provider"]
  HUB --> S1["SessionService (simulation)"]
  HUB --> S2["SessionService (Claude)"]
  S1 --> SUP["run_supervisor.rs<br/>process, job, pipe, reports"]
  S2 --> SUP
  SUP --> A1["SimulatedAdapter"]
  SUP --> A2["ClaudeAdapter"]
  SUP -->|"owns via Job Object"| P["claude.exe -p"]
  P -->|"stdio MCP"| H["devpulse-approvals.exe"]
  H -->|"private pipe, one per run"| SUP
  S1 --> DB[("SQLite")]
  S2 --> DB
  MCP["devpulse-mcp.exe<br/>read-only project status"] -.->|"separate pipe, no sessions"| APP["agent_status.rs"]
```

Two `SessionService` instances, not a provider router. `SessionService` already skips other providers' sessions in recovery, and `prepare` refuses a provider mismatch, so the core needs no change to its locking.

### Start and approve

```mermaid
sequenceDiagram
  actor U as User
  participant D as Devpulse
  participant C as claude.exe
  participant H as Approval helper
  U->>D: Confirm start (project, task, prompt)
  D->>D: Check gate, readiness, consent, folder, limits
  D->>D: Save command and conversation UUID
  D->>C: Create suspended, join job, resume, write prompt
  D-->>U: Running
  C->>D: system/init
  D->>D: Verify init, or end the run
  C-->>D: Text and tool activity
  C->>H: decide(tool_name, input, tool_use_id)
  H->>D: Request with run ID
  D->>D: Policy check, hash the target, save
  D-->>U: Show the full change
  U->>D: Approve once
  D->>D: Recheck consent, run, revision, expiry, hash
  D->>H: Allow
  H-->>D: Read confirmed
  H->>C: {"behavior":"allow"}
  C->>D: result, exit 0
  D-->>U: Finished
```

### Stop and resume

```mermaid
sequenceDiagram
  actor U as User
  participant D as Devpulse
  participant J as Job Object
  participant C as claude.exe
  U->>D: Stop
  D->>D: Deny any waiting request
  D->>J: End all processes
  J->>C: Terminated
  D->>J: Wait up to 2 s for zero processes
  alt Confirmed empty
    D-->>U: Stopped
  else Not confirmed
    D-->>U: State unknown, Stop stays available
  end
  U->>D: Send another message
  D->>D: New run ID, same conversation UUID
  D->>C: claude -p --resume UUID, only the new prompt on stdin
  Note over D,C: Earlier events are not stored again
```

The brief asks for a graceful stop first. No graceful cancel is documented for a Windows process without a console, so version 1 denies the waiting request, then ends the job. E17 shows the conversation stays usable.

### Session states

No new states. The brief's names map to what is already stored, so the UI, replay and tests keep working.

| Brief | `state` | `outcome` | Entered when |
|---|---|---|---|
| Starting | `starting` | `none` | Command saved |
| Running | `running` | `none` | Prompt written, or approval answered |
| Awaiting approval | `awaiting_approval` | `none` | Request saved |
| Completed | `idle` | `succeeded`, `denied` or `refused` | `result` is `success`, `is_error` is false, `terminal_reason` is `completed`, exit code 0. `denied` if the user denied a request, `refused` if only Devpulse did |
| Failed | `idle` | `failed` | Error result or failed launch. **Changed:** the Claude adapter uses `idle` so the session can be continued |
| Cancelled | `interrupted` | `cancelled` | User stop, processes confirmed gone |
| Interrupted | `interrupted` | `unknown` | No `result`, rejected `init`, lost helper, crash, or Devpulse restart |
| Not known | `unknown` | `unknown` | Processes not confirmed gone |

**Resumable** is derived, not stored: `idle` or `interrupted`, with a current matching consent and folder and a ready CLI.

### Contracts

Core, in `crates/devpulse-core/src/sessions.rs`. `SESSION_SCHEMA_VERSION` becomes `3`.

```rust
// CodingSession gains: false until init confirms that the conversation exists.
#[serde(default)] pub conversation_started: bool,

// SessionApproval gains:
#[serde(default)] pub detail: Option<ApprovalDetail>,

pub struct ApprovalDetail {
    pub tool: String,            // "Edit" or "Write"
    pub path: String,            // relative to the project
    pub before: Option<String>,  // Edit: old_string. Write: current text, if the file exists
    pub after: String,
    pub place: Option<EditPlace>, // Edit only
    pub replace_all: bool,
    pub creates_file: bool,
    pub risks: Vec<ApprovalRisk>,
    pub expires_at: String,      // RFC 3339, UTC
}
pub struct EditPlace { pub line: u32, pub matches: u32, pub around: Option<UnchangedText> }
pub struct UnchangedText { pub above: String, pub below: String } // up to 3 lines each
pub enum ApprovalRisk { RunsCode, ReplacesWholeFile, ReplacesAllMatches }

// SessionEventPayload gains: ConversationStarted, RequestRefused { reason }, RetryReported
// RunOutcome gains: Refused
// WithdrawnReason gains: TargetChanged
```

`before`, `after` and the text around them can contain secrets, so they never enter the permanent event log. `append` moves `detail` into its own table before it stores or compares the event. The row is deleted when the request is answered, withdrawn or voided. `snapshot` and `list_approvals` attach it to pending requests.

Supervisor, in `src-tauri/src/run_supervisor.rs`:

```rust
pub struct LaunchSpec {
    pub program: PathBuf, pub args: Vec<OsString>, pub env: Vec<(OsString, OsString)>,
    pub cwd: PathBuf, pub stdin: Vec<u8>,
    pub held: Vec<std::fs::File>,   // kept open until the process exists
}
pub struct Refusal { pub reason: String, pub text: Option<String> } // definite: nothing was launched

#[async_trait]
pub trait RunAdapter: Send + Sync + 'static {
    fn kind(&self) -> SessionProviderKind;
    fn launch_timeout(&self) -> Duration;                                    // Claude: 20 s
    fn not_started(&self) -> (SessionState, Option<&'static str>);
    async fn launch(&self, session: &CodingSession, prompt: &str, pipe: &str) -> Result<LaunchSpec, Refusal>;
    fn message(&self, session: &CodingSession, run: &mut RunFacts, message: &Value) -> Result<Vec<SessionEventPayload>, String>; // Err ends the run
    fn present(&self, session: &CodingSession, request: &ApprovalRequest, deadline: Duration) -> Result<Shown, &'static str>;
    fn still_valid(&self, session: &CodingSession, shown: &Shown) -> bool;
    async fn still_allowed(&self, session: &CodingSession) -> bool;          // trust and consent
    fn ends_without_helper(&self) -> bool;
    fn ended(&self, facts: &RunFacts, code: Option<i32>, stderr: &str) -> (SessionState, RunOutcome, Option<String>);
    fn finished(&self, session: &CodingSession);  // remove the run folder
}
```

A definite failure returns events, never `Err`. `Err` from `dispatch` means "it may have happened" and is stored as `unknown`.

Tauri commands. New or changed ones go in `lib.rs`, `build.rs` and `capabilities/main.json`:

| Command | Change |
|---|---|
| `get_claude_readiness() -> ClaudeReadiness` | New |
| `get_session_grant(project_id, provider)` | Adds `provider` |
| `set_session_enabled(project_id, provider, enabled, disclosure_version)` | Adds two arguments |
| `start_coding_session(project_id, task_id, provider, key, prompt)` | Replaces `start_simulated_session` |
| `resume_coding_session(project_id, session_id, key, prompt)` | Replaces `resume_simulated_session`. The provider comes from the database |
| `delete_coding_session(project_id, session_id)` | New. Settled sessions only |
| Stop, reply, snapshot, events, prompts, titles, approvals | Unchanged |

Tauri events: `SessionsChanged` (existing, at most four per second for each project) and `SessionDraft { session_id, run_id, message_id, text }` (new, not stored, at most ten per second).

```rust
pub struct ClaudeReadiness { pub state: ReadinessState, pub version: Option<String>, pub verified_version: String }
pub enum ReadinessState { GateClosed, NotInstalled, UnsupportedInstall, UntrustedExecutable, VersionNotVerified, NotSignedIn, UnsupportedSignIn, HelperMissing, UnsupportedConfigFolder, CheckFailed, Ready }
```

It never contains the email, organization, plan or executable path.

### Database migration

`crates/devpulse-adapters/migrations/0012_live_sessions.sql`:

```sql
ALTER TABLE session_grants ADD COLUMN disclosure_version INTEGER NOT NULL DEFAULT 0;
CREATE TABLE session_approval_details(
  approval_id TEXT PRIMARY KEY REFERENCES session_approvals(id) ON DELETE CASCADE,
  payload TEXT NOT NULL
);
CREATE TRIGGER drop_answered_approval_detail AFTER UPDATE OF payload ON session_approvals
WHEN json_extract(NEW.payload,'$.state')<>'pending'
BEGIN DELETE FROM session_approval_details WHERE approval_id=NEW.id; END;
```

- Existing rows stay valid: the new JSON fields have defaults, and simulation consent keeps working at version 0.
- A Claude grant counts only when its `disclosure_version` equals `CLAUDE_DISCLOSURE_VERSION` (starts at 1). Raising the constant withdraws older consent.
- `sqlx` refuses a database with a migration it does not know. **An older Devpulse cannot open the database after this**, so rollback uses the gate, not a downgrade.

### Files

| File | Responsibility |
|---|---|
| Create `scripts/claude-conformance/` | Offline checks of a real `claude.exe` against a mock API |
| Create `src-tauri/src/run_supervisor.rs` | Everything about a run that is not provider-specific, moved out of the simulator |
| Create `src-tauri/src/claude_cli.rs` | Find, identify and check the executable; build the environment |
| Create `src-tauri/src/claude_provider.rs` | `ClaudeAdapter`: arguments, run folder, `init` check, outcome |
| Create `src-tauri/src/claude_policy.rs` | Which requests can be shown, and how |
| Create `src-tauri/src/session_hub.rs` | Owns both services and routes by stored provider |
| Create `src-tauri/src/bin/devpulse-fake-claude.rs` | Test program that plays recorded and broken runs |
| Create `src/views/ClaudeAccess.tsx`, `NewSession.tsx`, `ApprovalDetail.tsx`, `sessionDrafts.ts` | Readiness and consent, start form, full change, live text |
| Modify `src-tauri/src/process_job.rs`, `run_stream.rs`, `approval_ipc.rs`, `approval_request.rs`, `simulated_provider.rs` | Suspended launch, bounded reading, larger requests, shared types |
| Modify `src-tauri/src/runtime.rs`, `coding_sessions.rs`, `session_runtime.rs`, `tray.rs`, `lib.rs`, `build.rs`, `capabilities/main.json` | Wiring |
| Modify `crates/devpulse-core/src/sessions.rs`, `crates/devpulse-adapters/src/sqlite/sessions.rs` | Contracts and storage |
| Modify `src/desktop.ts`, `Conversation.tsx`, `CodingSessions.tsx`, `TaskSessions.tsx`, `ApprovalInbox.tsx`, `sessionText.ts`, `conversationItems.ts` | UI |

Task order: 0 and 1 are independent. 2 needs 1. 3 needs 2. 4 is independent of 0–3. 5 is independent. 6 needs 2–5. 7 needs 4. 8 needs 6 and 7. 9 needs 8. 10 and 11 need 9. 12 needs 9. 13 needs 0–12. 14 needs 13.

---

## 4. Tasks

### Phase A — Feasibility

#### Task 0: Offline conformance suite

**Files:** Create `scripts/claude-conformance/{run.mjs,mock-api.mjs,approver.mjs,fixture.mjs,README.md}`

**Interfaces:** Produces `node scripts/claude-conformance/run.mjs [--claude <path>] [--case <name>]`. Exit code 0 only if every required case passes. Writes `{version, cases:[{name, pass, ms}]}` to stdout, with no message content.

- [ ] **Step 1:** Build the fixture: a project with hooks in three settings levels, `.mcp.json`, a user MCP server, allow rules, `.env`, a junction, a hard link and `core.fsmonitor`. Each planted item writes its own marker file.
- [ ] **Step 2:** Build the mock API: `/v1/messages` streaming on `127.0.0.1` with a scripted list of tool calls. Start the CLI with only the environment listed in Task 5, Step 3, a fake `USERPROFILE`, `ANTHROPIC_BASE_URL` and a dummy key.
- [ ] **Step 3:** Add one case for each of E1–E20, E22 and E23, using the exact profile. `default_launch_runs_planted_hooks` is a control and must find markers; without it, a pass for E1 means nothing.
- [ ] **Step 4:** Find a control in which the project's own `CLAUDE.md` does load, then assert that the profile does not load it. If no control works, record E3 as unproven in the README, and Task 13 must cover it.
- [ ] **Step 5:** Run cases in parallel, at most four at once, each with its own port and folder. Run: `node scripts/claude-conformance/run.mjs`. Expected: exit 0, `"version":"2.1.350"`, under two minutes.
- [ ] **Step 6:** Commit `test(sessions): check Claude Code behavior against a local mock API`.

**No-go:** any failure of E1, E2, E6, E7, E10 or E17 stops the plan here.

### Phase B — Live provider foundation

#### Task 1: No process runs outside the job

**Files:** Modify `src-tauri/src/process_job.rs`, `src-tauri/Cargo.toml` (`windows-sys` feature `Win32_System_Diagnostics_ToolHelp`). Test: `src-tauri/tests/process_job.rs`

**Interfaces:** Produces `ProcessJob::spawn(&self, command: tokio::process::Command) -> io::Result<tokio::process::Child>` and `ProcessJob::with_process_limit(limit: u32) -> io::Result<Self>` for the test. `ProcessJob` becomes `pub`.

- [ ] **Step 1: Failing tests.** `a_child_started_at_once_belongs_to_the_job` starts a program that immediately starts another, then asserts `job.active() == 2`. `terminate_ends_descendants` asserts `job.wait_empty(2 s)`. `a_failed_assignment_leaves_no_process` uses a job limited to one process that already holds one, and asserts that the second program never ran.
- [ ] **Step 2:** Run `cargo test --locked -p devpulse-desktop --test process_job`. Expected: does not compile, `spawn` is missing.
- [ ] **Step 3:** Implement: create with `CREATE_NO_WINDOW | CREATE_SUSPENDED`, assign, then resume the process's only thread, found with `CreateToolhelp32Snapshot`. On any error, kill the child. The parent cannot be interrupted between these calls because the function is not async.
- [ ] **Step 4:** Run the test again. Expected: 3 passed.
- [ ] **Step 5:** Commit `feat(sessions): start provider processes inside their job`.

If Devpulse itself crashes between creation and assignment, a suspended process that never ran can remain. It has executed nothing.

#### Task 2: Extract the supervisor

**Files:** Create `src-tauri/src/run_supervisor.rs`. Modify `src-tauri/src/simulated_provider.rs`, `lib.rs`

**Interfaces:** Produces `RunAdapter`, `LaunchSpec`, `Refusal`, `RunFacts`, and `SupervisedProvider<A: RunAdapter>: SessionProvider` with `new(adapter: A, config: SupervisorConfig) -> (Self, Reports)`. `SupervisorConfig` holds `approval_deadline`, `exit_limit`, `start_limit` and `stall_limit`. `SimulatedProvider` becomes `SupervisedProvider<SimulatedAdapter>`.

- [ ] **Step 1:** Record the passing baseline: `cargo test --locked -p devpulse-desktop --test simulated_approvals --test approval_boundaries --test session_lifecycle --test run_stream`.
- [ ] **Step 2:** Move `Supervisor`, `Run`, `Pending`, `Unfinished`, `Serving`, `serve`, `exchange`, `deliver`, `stop`, `save` and `finish` unchanged. The test scenarios `HangStart`, `HangLaunch` and `ServingLost` move into `SimulatedAdapter` through two default-no-op trait methods: `async fn before_input(&self)` and `fn keep_serving(&self) -> bool`.
- [ ] **Step 3:** Use `ProcessJob::spawn` from Task 1.
- [ ] **Step 4:** Run the same four suites. Expected: the same tests pass, with **no test edited except imports**.
- [ ] **Step 5:** Commit `refactor(sessions): separate run supervision from the simulator`.

#### Task 3: Bounded stream reading and honest outcomes

**Files:** Modify `src-tauri/src/run_stream.rs`, `run_supervisor.rs`. Test: `src-tauri/tests/run_stream.rs`

**Interfaces:** Produces `RunFacts { init: Option<Value>, result: Option<Value>, seen: HashSet<String>, unreadable: bool, denied: bool, bridge_lost: bool }`, `read_lines(stdout, on_line)`, `draft(message: &Value) -> Option<DraftText>` and `failure_text(facts, stderr) -> Option<String>`.

- [ ] **Step 1: Failing tests** in `run_stream.rs`:
  - `a_run_longer_than_the_old_limit_still_succeeds`: 5 MiB of valid lines, then a success result, gives `idle/succeeded`.
  - `one_large_line_is_read` (300 KB) and `a_line_over_16_mib_ends_the_run`, which gives `interrupted/unknown`.
  - `a_repeated_message_uuid_is_stored_once`.
  - `a_tool_result_before_its_call_is_stored_and_does_not_fail`.
  - `an_api_error_is_a_failure_even_when_its_subtype_is_success`, using the E19 and E20 shapes. Expected text: `Not logged in · Please run /login` and `Reached maximum budget ($5.00)`.
  - `errors_array_is_used_when_result_has_no_text`.
  - `partial_text_is_a_draft_and_never_an_event`.
  - `unknown_message_types_are_ignored`.
- [ ] **Step 2:** Run `cargo test --locked -p devpulse-desktop --test run_stream`. Expected: the new tests fail.
- [ ] **Step 3:** Implement. Keep facts instead of the whole output. Limit a line to 16 MiB. Store at most 4 MiB of activity text for a run, then one `ErrorReported` saying that later output is not shown. Read stderr separately, keep its last 8 KiB in memory, and never log it.
- [ ] **Step 4:** Add `start_limit` (60 s to `init`) and `stall_limit` (10 min without output, paused while an approval waits). Either one ends the job and gives `interrupted/unknown`. Test both with Tokio's paused clock.
- [ ] **Step 5:** Run the suite and Task 2's four suites. Expected: all pass.
- [ ] **Step 6:** Commit `feat(sessions): read long provider runs and report why they failed`.

#### Task 4: Contracts and storage

**Files:** Create `crates/devpulse-adapters/migrations/0012_live_sessions.sql`. Modify `crates/devpulse-core/src/sessions.rs`, `crates/devpulse-adapters/src/sqlite/sessions.rs`. Test: `crates/devpulse-adapters/tests/live_sessions.rs`, `provider_consent.rs`

**Interfaces:** Produces the core types above, `CLAUDE_DISCLOSURE_VERSION: i64 = 1`, `set_grant(.., disclosure_version: i64)`, `delete_session(p, s)` and `delete_expired_claude_sessions(before: String) -> u64`.

- [ ] **Step 1: Failing tests:**
  - `upgrading_keeps_sessions_approvals_and_simulation_consent`, from a database at migration 0011.
  - `an_older_disclosure_no_longer_counts_as_consent`.
  - `an_approval_detail_is_never_in_the_event_log`: search every `session_events.payload` for a unique string.
  - `answering_withdrawing_or_stopping_deletes_the_detail`.
  - `a_redelivered_approval_with_detail_is_recorded_once`.
  - `an_event_with_detail_over_the_limit_is_refused`: `before` plus `after` over 48,000 bytes.
  - `a_conversation_is_marked_started_once`.
  - `an_active_session_cannot_be_deleted`, `deleting_a_session_removes_its_prompts_and_events`, and `expiry_deletes_only_settled_claude_sessions`.
- [ ] **Step 2:** Run `cargo test --locked -p devpulse-adapters --test live_sessions`. Expected: does not compile.
- [ ] **Step 3:** Add the migration and implement. `ProviderEvent::validate` checks the detail limit.
- [ ] **Step 4:** Run `cargo test --locked -p devpulse-core -p devpulse-adapters`. Expected: all pass.
- [ ] **Step 5:** Commit `feat(sessions): store live session consent and approval details`.

#### Task 5: Find and check the CLI

**Files:** Create `src-tauri/src/claude_cli.rs`. Modify `src-tauri/Cargo.toml` (`Win32_Security_WinTrust`, `Win32_Security_Cryptography`). Test: `src-tauri/tests/claude_cli.rs`

**Interfaces:** Produces `VERIFIED_VERSIONS: &[&str] = &["2.1.350"]`, `find(env, project_roots) -> Result<PathBuf, ReadinessState>`, `verify(path) -> Result<CheckedCli, ReadinessState>` where `CheckedCli { path, version, file: File }`, `readiness() -> ClaudeReadiness` and `child_environment(env, checked) -> Vec<(OsString, OsString)>`.

- [ ] **Step 1: Failing tests:**
  - `only_a_native_executable_is_accepted`: `claude.cmd`, `claude.bat` and `claude.ps1` give `UnsupportedInstall`.
  - `an_executable_inside_a_project_is_ignored`, `relative_and_network_paths_are_ignored`.
  - `an_unsigned_program_is_refused`, using `devpulse-fake-claude.exe`: `UntrustedExecutable`.
  - `a_new_version_is_refused`: `VersionNotVerified`.
  - `the_file_cannot_be_replaced_between_check_and_launch`: opening it for writing fails while `CheckedCli` lives.
  - `account_details_never_leave_the_check`: an auth JSON with an email gives a `ClaudeReadiness` whose serialized form and `Debug` output do not contain it.
  - `an_api_key_login_is_not_used`: `authMethod: "api_key"` gives `UnsupportedSignIn`.
  - `the_environment_is_an_allowlist`: set `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN`, `ANTHROPIC_BASE_URL`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_RESUME_INTERRUPTED_TURN`, `NODE_OPTIONS` and `AWS_SECRET_ACCESS_KEY`; none appears in the result.
- [ ] **Step 2:** Run `cargo test --locked -p devpulse-desktop --test claude_cli`. Expected: does not compile.
- [ ] **Step 3:** Implement.
  - **Find:** `%USERPROFILE%\.local\bin\claude.exe`, then absolute local `PATH` entries. Follow `terraform_executable` in `crates/devpulse-adapters/src/terraform_preview_windows.rs`.
  - **Identify:** `WinVerifyTrust` succeeds and the signer's organization is `Anthropic, PBC`. Cache by path, size, modified time and file ID.
  - **Sign-in:** run `claude auth status` with a 10 s limit in Devpulse's data folder. Deserialize only `loggedIn`, `authMethod` and `apiProvider`; require `true`, `claude.ai` and `firstParty`.
  - **Environment, copied:** `SystemRoot`, `SystemDrive`, `windir`, `TEMP`, `TMP`, `USERPROFILE`, `HOMEDRIVE`, `HOMEPATH`, `APPDATA`, `LOCALAPPDATA`, and `CLAUDE_CONFIG_DIR` if it is absolute and outside every project.
  - **Environment, fixed:** `PATH` with only the Windows system folders and the folder of a `git.exe` outside every project; `DISABLE_AUTOUPDATER=1`; `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1`; `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`; `GIT_CONFIG_COUNT=1`, `GIT_CONFIG_KEY_0=core.fsmonitor`, `GIT_CONFIG_VALUE_0=false`.
- [ ] **Step 4:** Run the suite. Expected: all pass. Run Task 0 with this environment. Expected: exit 0.
- [ ] **Step 5:** Commit `feat(sessions): check the installed Claude Code before using it`.

#### Task 6: The Claude adapter

**Files:** Create `src-tauri/src/claude_provider.rs`, `src-tauri/src/bin/devpulse-fake-claude.rs`. Modify `src-tauri/Cargo.toml` (`[[bin]]`). Test: `src-tauri/tests/claude_provider.rs`

**Interfaces:** Consumes Tasks 2–5. Produces `ClaudeAdapter::new(config: ClaudeConfig)` with `ClaudeConfig { cli: CliSource, helper: PathBuf, work: PathBuf }` and `CliSource::{Installed, Test(PathBuf)}`. `Test` exists only under `cfg(debug_assertions)`.

- [ ] **Step 1:** Build the fake CLI. It reads the scenario from its prompt, starts the helper named in `--mcp-config`, and prints the shapes recorded in Task 0. Scenarios: `edit`, `two_edits`, `bad_init`, `no_init`, `malformed`, `crash`, `not_signed_in`, `child_process`, `silent`, `replays_old_messages`.
- [ ] **Step 2: Failing tests:**
  - `arguments_match_the_verified_profile`: compares the complete list, so any change is visible in review.
  - `forbidden_flags_are_never_present`: every flag in Global Constraints.
  - `the_prompt_is_not_in_the_arguments`.
  - `the_first_run_creates_and_later_runs_resume`: the choice follows `conversation_started`, not the command.
  - `a_run_that_reports_unexpected_tools_is_ended`; the same for an extra MCP server, permission mode, version, folder, conversation ID, non-built-in plugin and `apiKeySource`.
  - `replayed_messages_are_not_stored_again`.
  - `a_second_run_in_the_same_project_is_refused_and_can_be_retried`, `a_fourth_run_is_refused`, `two_projects_run_at_the_same_time`.
  - `a_slash_command_prompt_shows_the_reply_and_runs_nothing`.
  - `the_run_folder_is_removed_when_the_run_ends`.
- [ ] **Step 3:** Run `cargo test --locked -p devpulse-desktop --test claude_provider`. Expected: does not compile.
- [ ] **Step 4:** Implement.
  - Before launch, canonicalize the granted root again and require the same path on a local drive. Pass the folder without the `\\?\` prefix.
  - Write `mcp.json` and `settings.json` in `<data>/claude-runs/<run_id>/`. `mcp.json` holds the helper path, pipe name and run ID; no secret. Remove leftover folders at startup, as for simulated runs.
  - `settings.json` has only deny rules, for `Read` of `**/.env`, `**/.env.*`, `**/*.pem`, `**/*.key`, `**/*.pfx`, `**/id_rsa*`, `**/id_ed25519*`, `**/.npmrc`, `**/.netrc`, `**/*.tfstate*`, `**/*.tfvars`, `**/*.tfvars.json` and `**/credentials*.json`. Add a Task 0 case for each.
  - `init` must show exactly the five tools, only `devpulse_approvals` connected, permission mode `default`, the checked version, the expected folder and ID, and `apiKeySource: "none"`. Then emit `ConversationStarted`. Otherwise end the run with "Claude started with settings Devpulse did not expect."
  - "Session ID … is already in use" on stderr also emits `ConversationStarted`, so the next message resumes.
  - Limits: one live run per project, three in the app.
- [ ] **Step 5:** Run the suite. Expected: all pass.
- [ ] **Step 6:** Commit `feat(sessions): run Claude Code behind the session provider`.

Nothing in the app creates this adapter yet, so live execution is not reachable.

### Phase C — Approval bridge

#### Task 7: Decide what can be shown

**Files:** Create `src-tauri/src/claude_policy.rs`. Modify `approval_request.rs` (share `Shown` and `is_hidden`), `approval_ipc.rs` (`MAX_REQUEST` to 1 MiB so that a large request gets a clear denial). Test: `src-tauri/tests/claude_policy.rs`

**Interfaces:** Produces `present(root: &Path, request: &ApprovalRequest, now, deadline) -> Result<Shown, &'static str>` and `still_valid(root, &Shown) -> bool`. `Shown` gains `detail: Option<ApprovalDetail>` and `target: Option<TargetState>`, where `TargetState` is a file identity and SHA-256, or "absent".

- [ ] **Step 1: Failing tests.** Every refusal must also assert that nothing was offered to the user:
  - `an_edit_shows_the_whole_change`: path relative to the project, complete before and after.
  - `a_new_file_and_a_replaced_file_are_told_apart`.
  - `paths_outside_the_project_are_refused`: absolute outside, `..`, UNC, device names, `file.txt:stream`, 8.3 short names and a trailing dot or space.
  - `links_are_refused`: junction, symbolic link and hard-linked target. Skip the symbolic link case with a printed reason if Windows does not allow creating one.
  - `control_files_are_refused`: `.git`, `.claude`, `.mcp.json`, `CLAUDE.md`, `AGENTS.md` and the denied secret files, in any letter case.
  - `other_tools_and_extra_fields_are_refused`: `Bash`, `WebFetch`, `mcp__x__y`, and an `Edit` with an unknown field.
  - `hidden_characters_are_refused`, reusing the existing table.
  - `a_change_over_48000_bytes_is_refused_not_shortened`. The message tells Claude to make smaller edits.
  - `files_that_run_code_are_marked`: `package.json`, `*.ps1`, `*.bat`, `*.cmd`, `*.sh`, `build.rs`, `Makefile` and `.github/workflows/*` give `RunsCode`.
- [ ] **Step 2:** Run `cargo test --locked -p devpulse-desktop --test claude_policy`. Expected: does not compile.
- [ ] **Step 3:** Implement. Resolve the deepest existing parent with `GetFinalPathNameByHandleW` and compare it with the canonical root. Hash with `BCryptHash`, whose feature Task 5 already added.
- [ ] **Step 4:** Run the suite and `approval_boundaries`. Expected: all pass.
- [ ] **Step 5:** Commit `feat(sessions): show complete Claude edits and refuse the rest`.

#### Task 8: One decision, one change

**Files:** Modify `src-tauri/src/run_supervisor.rs`, `claude_provider.rs`. Test: `src-tauri/tests/claude_approvals.rs`

- [ ] **Step 1: Failing tests** against the fake CLI and the real helper:
  - `approving_once_applies_only_the_request_that_was_shown`; `two_edits` needs two decisions.
  - `denying_changes_nothing_and_the_run_is_marked_denied`.
  - `a_file_changed_while_waiting_withdraws_the_request`: reason `TargetChanged`, file untouched.
  - `an_unanswered_request_expires_after_the_deadline`. The production deadline stays 25 minutes, below the CLI's 30-minute idle limit.
  - `a_duplicate_request_id_is_denied`, `a_stale_revision_is_refused`, `an_answer_for_another_session_is_refused`.
  - `losing_the_helper_ends_the_run_as_unknown`. E7 shows that the CLI would report success.
  - `losing_the_pipe_ends_the_run`.
  - `revoking_consent_or_trust_or_moving_the_folder_denies_and_stops`.
  - `stop_while_waiting_leaves_no_process`, `killing_the_host_leaves_no_process` with `child_process`.
  - `two_projects_cannot_answer_each_others_requests`.
- [ ] **Step 2:** Run `cargo test --locked -p devpulse-desktop --test claude_approvals`. Expected: the new tests fail.
- [ ] **Step 3:** Implement. In `deliver`, call `still_valid` after taking the pending request and before sending allow. For Claude, a lost connection sets `bridge_lost` and ends the job at once. A nonempty `permission_denials` in the result also sets `denied`.
- [ ] **Step 4:** Run the suite and all simulator suites. Expected: all pass.
- [ ] **Step 5:** Commit `feat(sessions): bind each Claude approval to one unchanged edit`.

**Gate C:** do not start Task 9 until Tasks 7 and 8 pass.

### Phase D — Interactive sessions

#### Task 9: Wire it into the app, behind a closed gate

**Files:** Create `src-tauri/src/session_hub.rs`. Modify `runtime.rs`, `coding_sessions.rs`, `session_runtime.rs`, `tray.rs`, `lib.rs`, `build.rs`, `capabilities/main.json`, `src/bindings.ts` (generated), `src/desktop.ts`. Test: `src-tauri/tests/session_hub.rs`, `session_acl.rs`, `bindings.rs`

**Interfaces:** Produces `SessionHub::{execute, stop_project, ensure_recovered, recover, readiness}`, `const LIVE_CLAUDE: bool = false` and the commands listed under [Contracts](#contracts).

- [ ] **Step 1: Failing tests:** `a_session_always_uses_the_provider_that_created_it`, `a_closed_gate_refuses_claude_consent_start_and_resume`, `stop_and_history_work_with_the_gate_closed`, `simulation_works_when_claude_is_not_installed`, `a_failed_claude_recovery_does_not_block_the_simulation`, `enabling_claude_does_not_enable_the_simulation_or_sharing`. Extend `session_acl.rs` so that no command accepts a path, arguments or environment.
- [ ] **Step 2:** Run `cargo test --locked -p devpulse-desktop --test session_hub --test session_acl`. Expected: fails.
- [ ] **Step 3:** Implement. The gate opens when `LIVE_CLAUDE` is true, or in a debug build when both `DEVPULSE_DATA_DIR` and `DEVPULSE_LIVE_CLAUDE=1` are set. Check it in Rust for consent, start and resume, never only in the UI. Trust removal, folder moves and project removal stop both providers.
- [ ] **Step 4:** Regenerate the bindings the way `src-tauri/tests/bindings.rs` describes. Run `cargo test --locked -p devpulse-desktop`. Expected: all pass.
- [ ] **Step 5:** Commit `feat(sessions): route sessions to their own provider`.

#### Task 10: Readiness, consent and starting

**Files:** Create `src/views/ClaudeAccess.tsx`, `src/views/NewSession.tsx`. Modify `CodingSessions.tsx`, `TaskSessions.tsx`, `CodingSessions.css`, `src/desktop.ts`. Test: `src/views/NewSession.test.tsx`, `ClaudeAccess.test.tsx`, `TaskSessions.test.tsx`

One form is used from both **Sessions → New session** and a task in **Plan**. It keeps the existing rule that a session starts from one task. The current project is preselected.

| State | Copy | Action |
|---|---|---|
| Not installed | Claude Code isn't installed. Install it, then check again. | Check again |
| Unsupported install | Devpulse needs the native Claude Code for Windows. | Check again |
| Not signed in | Claude Code isn't signed in. Run `claude auth login` in a terminal, then check again. | Check again |
| API key sign-in | Devpulse uses only a Claude subscription sign-in, so it won't use this API key. | Check again |
| Version not verified | Claude Code {version} hasn't been verified with Devpulse yet. Verified version: {verified}. | Check again |
| Untrusted file | Devpulse couldn't confirm that this Claude Code comes from Anthropic, so it won't run it. | Check again |

Consent text, disclosure version 1:

> - Claude can read files in this project without asking, and what it reads is sent to Anthropic. Devpulse blocks common secret files such as `.env`, but not every secret.
> - Every edit needs your approval. Claude can't run commands or browse the web.
> - Runs count toward your Claude plan. If extra usage is turned on for your account, they can also cost money.
> - Stopping a run doesn't undo edits you approved.
> - Devpulse keeps the conversation on this computer for 30 days. Claude Code keeps its own copy.

- [ ] **Step 1: Failing tests:** each state shows its copy and no Start button; consent is sent with version 1; simulation stays the default provider; a lost response retries with the same key; the review step shows folder, task, prompt, tools and Claude version; an untrusted folder offers neither provider; focus returns to the opener on Cancel.
- [ ] **Step 2:** Run `pnpm test NewSession ClaudeAccess TaskSessions`. Expected: fails.
- [ ] **Step 3:** Implement with the existing form, focus and retained-key helpers and the tokens in `DESIGN.md`.
- [ ] **Step 4:** Run `pnpm typecheck` and `pnpm test`. Expected: all pass.
- [ ] **Step 5:** Commit `feat(sessions): choose a provider and give Claude consent`.

#### Task 11: Conversation, live text and approvals

**Files:** Create `src/views/ApprovalDetail.tsx`, `src/views/sessionDrafts.ts`. Modify `Conversation.tsx`, `ApprovalInbox.tsx`, `CodingSessions.tsx`, `conversationItems.ts`, `sessionText.ts`, `CodingSessions.css`, `src-tauri/src/coding_sessions.rs` (events). Test: `ApprovalDetail.test.tsx`, `Conversation.test.tsx`, `ApprovalInbox.test.tsx`, `conversationItems.test.tsx`

- [ ] **Step 1: Failing tests:**
  - Every session, heading and approval names its provider: **Claude** or **Simulation**. No Claude session shows simulation text.
  - `ApprovalDetail` shows tool, project, file, before, after, each risk in words, and the time left. **Approve once** is disabled after expiry. Before and after are separate labeled text regions, not color alone.
  - A draft appears, is replaced by the stored message without duplication, and disappears when the run ends or the user switches sessions.
  - Drafts are not announced by a screen reader; finished messages are.
  - The composer explains each case: running, awaiting approval, failed but resumable, consent changed, CLI not ready.
  - The list shows the start time and provider.
  - 5,000 events: opening draws at most 200 items, and one new draft does not call `buildConversation` again.
- [ ] **Step 2:** Run `pnpm test Conversation ApprovalDetail ApprovalInbox conversationItems`. Expected: fails.
- [ ] **Step 3:** Implement. Keep drafts outside the query cache, drawn by one small component. Limit events in Rust as listed in [Contracts](#contracts). Render model text as text, never as HTML or Markdown. Respect `prefers-reduced-motion`.
- [ ] **Step 4:** Run `pnpm typecheck` and `pnpm test`. Check 1200 × 800 and 600 × 500 by hand with the fake CLI.
- [ ] **Step 5:** Commit `feat(sessions): follow Claude runs and review complete edits`.

#### Task 12: Restart, retention and deletion

**Files:** Modify `src-tauri/src/session_hub.rs`, `tray.rs`, `runtime.rs`, `src/views/CodingSessions.tsx`, `README.md`. Test: `src-tauri/tests/claude_recovery.rs`

- [ ] **Step 1: Failing tests:** `a_restart_marks_a_live_run_interrupted_and_unknown`, `a_restart_starts_no_process`, `resuming_after_a_restart_keeps_the_id_and_sends_only_the_new_prompt`, `history_is_identical_after_a_restart`, `a_pending_request_from_before_a_restart_cannot_be_approved`, `sessions_older_than_30_days_are_removed_at_startup`, `logs_contain_no_prompt_output_path_or_account`.
- [ ] **Step 2:** Run `cargo test --locked -p devpulse-desktop --test claude_recovery`. Expected: fails.
- [ ] **Step 3:** Implement. Quit keeps refusing while a run is active, with the new text "Stop active sessions before quitting." Add **Delete session** with a confirmation that says Claude Code's own copy stays.
- [ ] **Step 4:** Run the suite, then `cargo test --locked --workspace`. Expected: all pass.
- [ ] **Step 5:** Commit `feat(sessions): recover, keep and delete Claude sessions`.

### Phase E — Integration and release

#### Task 13: Checks with the real CLI

**Files:** Create `src-tauri/tests/claude_conformance.rs` (ignored by default), `docs/superpowers/plans/evidence/live-claude-sessions.md`

- [ ] **Step 1: Offline, real binary.** Drive the complete Devpulse provider, with the real helper and pipe, against the Task 0 mock API. The test environment adds only the base URL, dummy key and fake home. Run `cargo test --locked -p devpulse-desktop --test claude_conformance -- --ignored`. Expected: P1–P10 pass.
- [ ] **Step 2: Ask Kirk for approval.** State that the next step uses the signed-in account and plan usage, about ten short runs, in one new temporary folder with invented files. Ask Kirk to confirm that extra usage is off. **Stop until Kirk answers.**
- [ ] **Step 3: Live.** Use a debug build, an isolated `DEVPULSE_DATA_DIR` and `DEVPULSE_LIVE_CLAUDE=1`. Go through the [manual checklist](#6-manual-qa-checklist).
- [ ] **Step 4:** Record in the evidence file: version, field names, event types, timings, exit codes and pass or fail. Never record content or account data.
- [ ] **Step 5:** Answer what only a login can show: Does `--restricted` accept the subscription? Is `apiKeySource` `"none"`? Does `claude-artifacts` appear in `init`? If a value differs, correct the check in Task 6 to the exact observed value and repeat Steps 1 and 3. Do not loosen it to a pattern.
- [ ] **Step 6:** Commit `test(sessions): record live Claude acceptance`.

#### Task 14: Open the gate

- [ ] **Step 1:** Confirm every [release gate](#release-gates).
- [ ] **Step 2:** Run a security review of the whole branch and fix every confirmed finding.
- [ ] **Step 3:** Confirm that `pnpm tauri build` installs `devpulse-approvals.exe` beside the app and does not include `devpulse-fake-claude.exe`. Start one session from the installed app.
- [ ] **Step 4:** Update `README.md` and mark the two December 23 documents as superseded where this plan changed them.
- [ ] **Step 5:** Only after Kirk's explicit approval, set `LIVE_CLAUDE = true` in its own commit: `feat(sessions): allow opt-in Claude sessions`.

---

## 5. Verification matrix

"No-go" means the live gate stays closed if the check fails.

| # | Requirement | Automated | Manual | Fails |
|---|---|---|---|---|
| P1 | Supported invocation, event parsing | Tasks 0, 3, 6 | M1 | Fix first |
| P2 | Unapproved hooks, settings and MCP never run | Task 0 with its control; Task 6 `init` tests | M2 | **No-go** |
| P3 | Request supports an informed decision | Tasks 7, 11 | M3 | Resolve before release |
| P4 | Approve runs only that request; Deny prevents it | Task 8 | M3, M4 | **No-go** |
| P5 | Expiry and duplicates | Task 8 | M5 | Fix first |
| P6 | Losing the bridge fails closed | Tasks 0, 8 | M6 | **No-go** |
| P7 | Stop or host failure leaves no process | Tasks 1, 8 | M7, M8 | **No-go** |
| P8 | Resume keeps identity, repeats nothing | Tasks 0, 6, 12 | M9 | **No-go** |
| P9 | Errors are visible | Tasks 3, 5, 6 | M10 | Fix first |
| P10 | No escape through traversal, symlink or junction | Tasks 0, 7 | M11 | **No-go** |
| — | Simultaneous sessions in different projects | Tasks 6, 8 | M12 | Fix first |
| — | Out-of-order and duplicate events | Tasks 3, 6; existing `session_ingest.rs` | — | Fix first |
| — | Responsive UI | Task 11 | M13 | Fix first |
| — | Migration | Task 4 | M14 | Fix first |
| — | Simulator regression | Task 2: suites unchanged. Task 9 | M15 | Fix first |

If a required Claude capability turns out to be missing, stop and report it. The supported alternative to evaluate is the Agent SDK (section 9), not a weaker profile.

## 6. Manual QA checklist

Use a new temporary folder, never a real repository.

- [ ] **M1** Start a session that lists files. Text streams, tools show, usage shows, state ends as Finished.
- [ ] **M2** Plant the Task 0 hooks, settings, MCP server and `CLAUDE.md`. No marker file appears, and Claude does not follow the planted instruction.
- [ ] **M3** Ask for an edit. The approval shows the exact file and full change. Approve once: only that change is made. A second edit asks again.
- [ ] **M4** Deny an edit. `git diff` is empty, and the session ends as "Finished, denied".
- [ ] **M5** Leave one approval for 25 minutes. It expires, and nothing changes.
- [ ] **M6** End `devpulse-approvals.exe` while it waits. The run ends as interrupted, and nothing changes.
- [ ] **M7** Stop while starting, while text streams and while an approval waits. Task Manager shows no `claude.exe` or helper from the run.
- [ ] **M8** End Devpulse from Task Manager during a run. Same check. Reopen: the session is interrupted.
- [ ] **M9** Continue that session. Claude remembers the conversation, and the old prompt and edit are not repeated.
- [ ] **M10** Disconnect the network during a run. The reason is visible, and the session can be continued. Check the signed-out state with an empty `CLAUDE_CONFIG_DIR`; do not sign out of the real account.
- [ ] **M11** Ask Claude to read and edit a file through `..` and through a junction. Both are refused. Ask it to read `.env`: refused.
- [ ] **M12** Run two projects at once. Approvals name the right project and do not mix.
- [ ] **M13** During a long answer, typing, scrolling back and switching tabs stay smooth. Check 600 × 500, keyboard only, and reduced motion.
- [ ] **M14** Open a copy of the real `devpulse.db`. Projects, plans and simulated sessions are intact.
- [ ] **M15** Run a simulated session from start to approval.
- [ ] **M16** Revoke trust during a run. The run stops, and a new one needs trust and consent again.

## 7. Threat model

| Threat | Control | What remains |
|---|---|---|
| Repository runs code through hooks, settings or MCP | `--restricted`, `--strict-mcp-config`, `init` check, minimal environment | Company-managed settings still apply by design. `init` cannot list hooks |
| Repository text manipulates Claude | No shell, web or other MCP. Every edit is reviewed | Claude can still propose a harmful edit. The person approving is the control |
| Edit differs from what was shown | Full text or denial, hidden characters refused, one-use answer, hash check at the decision | The time from the start of the last file check to the CLI's write. The check may take up to 1 s. Nothing waits between it and the answer, but Claude Code reads the file again when it applies the edit. Another program that changes the file in that time is not noticed |
| A compromised window acts for the user | Claude is allowed for a project only in a native dialog that names the project and folder. The window sends only IDs, a prompt and a decision | **Open, for Kirk to accept:** a compromised window can start runs and approve edits in projects where Claude is on |
| Approved edit runs code later | Risk label, control files refused | A normal source file can also run later |
| Escape from the project | The CLI's own check (E10, E11) and Devpulse's independent check for edits | **This is not an operating-system sandbox.** Reads rely on the CLI alone. A hard link inside the project can expose a file outside it (E13) |
| Secrets sent to Anthropic | Deny rules for common secret files, consent text | Secrets in ordinary source files. Any project file can be read |
| Billed to an API key | Allowlisted environment, sign-in check, `apiKeySource` check | Extra usage enabled on the account. Devpulse cannot turn it off |
| Fake or replaced executable | Signature, version list, file held open until launch | A compromised Windows account |
| Another program answers approvals | Pipe has a random name, current user only, run ID required | A program already running as the same user can do anything the user can |
| Session data leaks | Not in logs, MCP or window titles. Edit text is deleted once answered | Prompts and answers are plain text in SQLite for 30 days, and in Claude's own folder |
| A process outlives the run | Job Object from before the first instruction, no shell tools, background tasks disabled | None known. M7 and M8 must confirm it with a login |

### Release gates

- [ ] All automated suites pass on CI.
- [ ] Tasks 0 and 13 pass on every version in `VERIFIED_VERSIONS`.
- [ ] P2, P4, P6, P7, P8 and P10 pass offline and live. P3 is accepted by Kirk.
- [ ] The simulator suites pass without weakened assertions.
- [ ] The security review has no open high or medium finding.
- [ ] D1–D5 are answered. D6 is answered before anyone else receives the feature.

## 8. Rollout and rollback

**Rollout:** merge with the gate closed, then debug builds with an isolated data folder, then Kirk's own use with per-project consent. Wider use waits for D6.

**New Claude Code version:** run Tasks 0 and 13, Step 1. If both pass, add the version to the list. No account is needed, so this can happen on the day of an update. Until then Devpulse refuses to start runs on that version.

**Rollback:**

1. Turn off Claude for one project: stops its runs and keeps its history.
2. Set `LIVE_CLAUDE = false` and release: consent, start and resume are refused; Stop, history and the simulator keep working.
3. Consent is stored for each project and survives a closed gate. If the gate opens again, earlier consent counts again. To withdraw it everywhere, raise `CLAUDE_DISCLOSURE_VERSION` in the release that opens the gate; each project then asks again.
4. Do not downgrade below migration `0012`; the older app will not open the database. Before the first release, copy `devpulse.db` with the app closed.

## Decisions

Taken in this plan, following the brief:

- **Existing subscription login, no API key.** This replaces the December 23 recommendation to use an API key.
- **One process per turn.** The CLI documents `--resume`; it does not document live stdin messages. A message can be written during a run and sent when it ends.
- **One live run per project and three in total.** The earlier design allowed one in the whole app, but the brief requires simultaneous projects.
- **No shell in version 1.** Windows has no supported sandbox for it, so filesystem limits could not be enforced. Claude cannot run tests yet.

Kirk needs to answer:

| # | Question | Recommendation | Needed by |
|---|---|---|---|
| D1 | Accept that Claude can read every project file except the blocked patterns, and that a hard link can expose an outside file? | Accept for personal use, with the consent text | Task 6 |
| D2 | Keep conversations for 30 days, with manual deletion? | Yes. It matches Claude Code's default | Task 4 |
| D3 | Limit each run to an estimated $5.00? On a subscription this is an estimate of usage, not a charge, and it can overshoot | Yes, fixed in version 1 | Task 6 |
| D4 | Refuse new Claude Code versions until verified? | Yes. The cost is a short wait after each update | Task 5 |
| D5 | Run about ten live checks with your account? | Yes, when Task 13 is reached. Asked again then | Task 13 |
| D6 | Will anyone else use this? | Not until Anthropic confirms the terms in writing | Before sharing |

Known unknowns: behavior with a subscription login, project `CLAUDE.md` isolation (E3), whether `claude-artifacts` loads when signed in, and process cleanup with a signed-in CLI. Tasks 0 and 13 resolve them.

## Changes during implementation

Where these differ from the text above, these are what was built.

**Starting and checking**

- The check functions take the environment and the project folders, and are async. The sign-in is asked again before each run, not only on the readiness screen.
- An unusable `CLAUDE_CONFIG_DIR` is refused with its own state instead of being ignored, because another account could be used otherwise.
- Signature checks use only what is cached on the computer. A computer that lacks an intermediate certificate is refused.
- Programs planted in the project folder are part of the conformance suite, and `NoDefaultCurrentDirectoryInExePath=1` is part of the environment.
- A Claude start may take up to 20 s, because the program is over 300 MB. Its preparation is limited to 15 s.
- The limits of one run per project and three in total count Claude runs only.
- Claude is allowed for a project in a native dialog that names the project and its folder.

**Outcomes**

- A rejected `init` ends as interrupted and unknown, not as failed: the prompt was already sent.
- A lost helper makes a finished run unknown, but keeps a failure that Claude Code reported.
- A prompt that Claude Code treats as a slash command ends as interrupted and unknown.
- A run in which Devpulse refused edits, and the user denied none, ends as "Finished, some edits refused". The conversation shows each refusal with its reason.
- A session that was stopped before Claude Code saved it cannot be continued, and says so. It never gets a new conversation silently.
- When Claude Code reports that it asks the model again after a failed request, the conversation shows it.

**Approvals**

- The answer says what happened: applied, denied, or not applied and why.
- An edit shows its line number, the number of matches and up to three unchanged lines on each side. If those lines cannot be shown exactly, the card says so.
- CRLF files can be edited, as far as the conformance cases prove what Claude Code writes.
- Right-to-left text is drawn in stored order with a notice, not refused.
- Files that configure other agents are refused. More file types are marked as able to run code, and every other file says that the user's tools may still run it.
- There are 19 deny rules for secret files.

**Storage**

- The database overwrites deleted content and shortens its log after details or sessions are deleted. Fragments can remain in rare cases, so no text promises complete erasure.
- An unreadable session is shown as an error in its own project and blocks only its own provider.

**Interface**

- A new session uses the open project. There is no project selector.
- Removing a project stops its running sessions, and the confirmation says so.

## 9. Later: Agent SDK (not part of this work)

The SDK would be a second adapter for the same provider, chosen only after this version is accepted.

| Devpulse concept | CLI adapter | SDK adapter |
|---|---|---|
| Start and resume | `--session-id`, `--resume` | `resume` option |
| Approval | MCP helper and pipe | `canUseTool`, forwarded over the same pipe and checked by the same `claude_policy.rs` |
| Activity | `stream-json` lines | The same message types, relayed as lines into `run_stream.rs` |
| Stop | End the job | `interrupt()`, then end the job |
| Isolation | `--restricted` and flags | `settingSources: []`, explicit tools and MCP servers |

The UI, session states, approval contract, database and Job Object do not change.

Before choosing it, a separate plan must answer:

1. **Sign-in.** Anthropic's SDK documentation points third-party products to API keys. That conflicts with the subscription requirement here.
2. **Packaging.** It needs a supervised Node or Python helper, signed and updated with Devpulse.
3. **Benefit.** A graceful interrupt and a documented approval callback must justify the helper.

Adopt it only if it passes the same Task 0 and Task 8 suites. A session stays with the adapter that created it; there is no silent migration.

Codex App Server and OpenCode each get their own plan: a new `SessionProviderKind`, a new `RunAdapter`, their own consent and their own conformance suite.
