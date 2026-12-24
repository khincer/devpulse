# Claude session provider: verification and design

Status: proposed. "Required changes" marks the steps that are implemented, and no Claude session was started to write it.

Follows gate 2 of "Later phases and retirement gates" in `2026-12-22-native-sessions-design.md`. That spec and all code paths cited here are on branch `feat/planning-and-sessions` at `3e4c006`, not on `main`.

## Verdict

**No-go today for running Claude against a project. Go for building the provider plumbing against a stub, followed by one small probe that the user approves.**

Three things block a real run:

1. The provider port cannot carry a real run. It has no way to deliver events after a command returns.
2. A default `claude -p` launch runs repository hooks and MCP servers before any approval. Devpulse needs a restricted launch profile, and that profile has not been exercised.
3. The documented approval route has not been exercised on the installed version.

## Gates

| # | Gate | Decision | Why |
|---|---|---|---|
| 1 | Installed CLI identified | **Go** | 2.1.350, native executable, valid Anthropic signature |
| 2 | Launch | **Go to build** | Every flag is in the installed help. The exact combination is unproven |
| 3 | Streaming | **Go to build** | Documented; key fields observed live on 2.1.312 |
| 4 | Resume | **Go to build** | Documented; observed live on 2.1.312 |
| 5 | Approval | **No-go until probed** | The documented MCP route is untested here, and its input shape is not in the docs read |
| 6 | Cancel | **Go, by ending the process tree** | A graceful interrupt is not a documented CLI contract |
| 7 | Process-tree cleanup | **Go to build** | Devpulse's Job Object launcher is tested. It is unproven with Claude 2.1.350 |
| 8 | Permission boundaries | **No-go for a default launch.** Restricted profile: no-go until probed | Repository code can run without a prompt |
| 9 | Recovery after a crash | **Go for reporting "unknown"; no-go for claiming an outcome** | No documented way to read an outcome without sending a new prompt |
| 10 | Terms, personal local use | **User decision** | Official texts permit parts of this and leave a question open |
| 10b | Terms, distributing Devpulse with this feature | **No-go** | Needs the Commercial Terms and Anthropic's answer |
| 11 | Devpulse provider port | **No-go until changed** | See "Port mapping" and "Required changes" |

"Go to build" allows code and stub tests. It does not allow a real session.

## Evidence

Each claim below carries one of these labels:

- **[CLI]** Installed `claude` 2.1.350: `--version`, `--help`, subcommand help and file signature, read on 2026-12-23.
- **[Docs]** Official pages fetched on 2026-12-23 and listed under "Sources". They describe versions up to 2.1.357, so they can be ahead of the installed CLI.
- **[Live 2.1.312]** An earlier check that the user authorized for Tsukuru on 2026-10-28, stored in Engram as `sdd/p5-claude-code/livecheck` (#1185), plus Tsukuru's source, read without changes. It is 38 patch versions old. Tsukuru's stream fixtures were hand-built from observed fields; they are not raw recordings.
- **[Code]** Devpulse source.
- **[Test]** Run for this document.
- **Unproven** No evidence, or evidence only for another version or configuration.

`claude auth status` was not run, because its output can identify the account.

### Launch

- `-p` runs without a terminal. `--session-id <uuid>` sets the conversation ID, so Devpulse can store the ID before it launches anything. [CLI]
- Text prompts are read from stdin by default. The prompt never needs to appear in the process arguments. [Docs]
- Without a permission mode, `-p` starts in Manual mode from 2.1.302. Devpulse must still pass the mode explicitly. [Docs]
- The help lists `manual`; the docs say it is an alias of `default`. [CLI] [Docs]
- `--max-turns` is documented online but absent from the installed help. Do not use it unless the probe proves it. [CLI] [Docs]
- `--max-budget-usd` stops a run on a client-side estimate. Spend can pass the cap. [Docs]
- First output took about 1.9 s, and `init` took about 2.2 s more after the first prompt. [Live 2.1.312]

### Streaming

- `--output-format stream-json --verbose` writes one JSON object per line. [Docs]
- `system/init` reports the version, tools, MCP servers and permission mode. Hook events can come before it. [Docs]
- `result` ends a turn. An API failure can arrive as `subtype: "success"` with `is_error: true`, so the subtype alone must never mean success. [Docs] [Live 2.1.312]
- A crash can end the stream with no `result`. [Docs]
- Background work can start another turn after a `result`. The run is over only when the process has exited. [Docs]
- Unknown message types are normal and must be ignored safely. [Live 2.1.312]

### Resume

- `--resume <uuid>` continues a conversation, including one made with `-p`. Flags such as the permission mode are not restored and must be passed again. [Docs]
- An interrupted turn is left as it is, and the next prompt continues. `CLAUDE_CODE_RESUME_INTERRUPTED_TURN=1` would continue it automatically. Devpulse must remove that variable. [Docs]
- Two processes can resume the same session at once and append to the same transcript. The CLI did not prevent this. [Live 2.1.312]
- Transcripts are deleted after 30 days by default, so an old session may not be resumable. [Docs]

### Approval

There are two routes.

| | A. MCP permission tool | B. `stdio` control protocol |
|---|---|---|
| How | `--permission-prompt-tool mcp__<server>__<tool>` | `--permission-prompt-tool stdio` with `control_request` and `control_response` lines |
| Documented for the CLI | Yes, including the reply format | No. The value `stdio` is not in the help or CLI reference. The SDK reference mentions the protocol but does not specify it |
| Seen working | No | Yes [Live 2.1.312] |
| Extra parts | A small MCP server reached over a local pipe | None |
| Graceful interrupt | No | Yes [Live 2.1.312] |

**Decision (user, 2026-12-23): route A.** This settles the route only. It does not approve the probe, any spending or a real session. The phase rule asks for a documented protocol, and Devpulse already ships a helper (`devpulse-mcp.exe`) and named-pipe code (`src-tauri/src/agent_ipc.rs`) to build on.

Facts for route A:

- The reply is one text block: `{"behavior":"allow"}` or `{"behavior":"deny","message":"..."}`. [Docs]
- If the permission server is missing, the first call that needs a decision ends the run with exit code 1. That fails closed. [Docs]
- A stdio MCP call is aborted after 30 minutes without activity by default. `CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT=0` disables that check. The overall limit is about 28 hours. [Docs]
- The input the tool receives is **unproven**. The pages read do not specify it.
- Whether a waiting approval survives a crash: it does not. The answer channel belongs to the live process. `permissions_durable()` must return `false`.

A hook can also defer a call and let the process exit, which would make approvals durable. It needs hooks, which the restricted profile avoids, so it is out of scope for the first version.

### Cancel

- Closing stdin does not cancel. With an approval pending, the call was denied and the turn ran to the end. [Live 2.1.312]
- The documented graceful stops are SIGINT and the SDK's `interrupt()`. A Windows equivalent for a process without a console is **unproven**.
- The first version stops a run by terminating its Job Object. The transcript can keep an unfinished turn. Files already changed stay changed.

### Process-tree cleanup on Windows

- `terraform_preview_windows.rs` creates the child suspended and already inside a Job Object with `KILL_ON_JOB_CLOSE`, and passes only the listed handles. If Devpulse crashes, Windows closes the job handle and ends the tree. [Code]
- `native_timeout_terminates_descendants` passed on this machine on 2026-12-23. The launcher file is identical on `main` and the feature branch. The feature branch's own `native_stop_terminates_descendants` was not rerun. [Test]
- The same technique ended Claude and all 21 of its descendants. An interrupt alone left 18 of 21 alive after 1.5 s. [Live 2.1.312]
- **Risk:** the changelog says that since 2.1.196 long-running background commands can be handed off and survive their session, including on Windows, and 2.1.269 repeats this for PowerShell. If the receiving process is outside the job, the job cannot end it. This is **unproven** either way. The first version removes shell tools and sets `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1`.
- The Terraform launcher runs to completion, discards stdin and stderr, and caps total output. A session needs a long-lived version with a stdin pipe and a line reader.

### Permission boundaries

- `-p` skips the trust dialog. [CLI]
- By default, a `-p` run uses the repository's hooks, its `env` block and its helper commands, and connects its `.mcp.json` servers without asking, even in a folder never trusted in Claude. [Docs] **Devpulse approvals would not see any of that.**
- File reads inside the project, and read-only shell commands, do not ask. Approval therefore covers changes, not disclosure. Project files, including secrets, can be sent to Anthropic. [Docs]
- Bash sandboxing is not available on native Windows. [Docs]
- `--bare` skips hooks, but it never uses a subscription login. [CLI]
- `--restricted` removes command tools and WebFetch, confines file tools to the working directories, refuses `bypassPermissions`, and ignores user, project and local settings. `--strict-mcp-config` ignores other MCP servers. [CLI]
- Managed settings still apply under `--restricted`. Whether it also skips `CLAUDE.md`, memory and installed plugins is **unproven**.
- A project allow rule did not suppress an approval in the one case tested. Do not rely on that. [Live 2.1.312]

### Recovery after a lost response or crash

- `KILL_ON_JOB_CLOSE` means that a Devpulse crash also ends the run. No Claude process should remain to reconnect to.
- The transcript's location is documented, but its format is internal and can change in any release. [Docs] Devpulse must not derive an outcome from it.
- The documented way to ask a saved session a question is `claude -p --resume` with a new prompt. That costs usage and changes the session, so recovery must not do it.
- So the honest answer after a crash is: the run was interrupted, its outcome is unknown, and files may have changed. The user reviews the diff and decides whether to resume.

### Terms

This section reports the official texts. It is not legal advice.

- Pro, Max, Ultra and Free accounts use the Consumer Terms. Team, Enterprise and API accounts use the Commercial Terms.
- Running Claude Code inside a product requires the Commercial Terms, an unmodified binary, and each user's own credentials and billing.
- Developers of products should use API keys. They may not offer Claude.ai login or handle its credentials. The same page says this does not stop an end user from signing in to the unmodified binary with their own subscription.
- The Consumer Terms restrict automated access except with an API key "or where we otherwise explicitly permit it". Whether starting your own local CLI from your own desktop app is covered is **not settled by the texts read**.
- Subscription limits assume "ordinary, individual usage".
- The product may be described as running Claude Code in plain text. It may not use the name or logo as part of a feature name. The SDK guidelines allow "Claude" or "Claude Agent". Use the label **Claude**.

Rules for the design, whichever account is used: use the user's installed binary unmodified; never bundle it, sign in for the user, or read, store or log credentials.

## Design

### One process per run

Each start or resume launches one process, sends one prompt, and ends when that process exits. Devpulse keeps no idle Claude process. This uses only documented CLI behavior and makes "stop" and "crash" the same simple case.

Proposed launch, to be confirmed by the probe:

```text
claude.exe -p
  --output-format stream-json --verbose
  --session-id <uuid>            (start)  |  --resume <uuid>  (resume)
  --permission-mode manual
  --restricted
  --tools "Read,Glob,Grep,Edit,Write"
  --strict-mcp-config
  --mcp-config <private file for this run>
  --permission-prompt-tool mcp__devpulse_approvals__decide
  --max-budget-usd <limit chosen by the user>
```

- The prompt goes through stdin. Then stdin is closed.
- The working directory is the granted root, checked again immediately before launch.
- The first version has no shell, web access, subagents, or other MCP servers.
- No permission-bypass option, `acceptEdits`, `auto`, or allow rule is ever passed.

**Executable.** Accept only an absolute path to a native `claude.exe` outside the project; refuse `.cmd` and `.bat` files. Run `--version` before each launch and accept only versions that passed the probe. The first accepted version is the one probed. Set `DISABLE_AUTOUPDATER=1` for the child. The user's other Claude processes can still update the CLI, in which case Devpulse blocks new runs until that version is checked.

**Environment.** Build it from an allowlist. Always remove host-session markers such as `CLAUDECODE`, `CLAUDE_CODE_SESSION_ID` and `CLAUDE_CODE_CHILD_SESSION`, along with `CLAUDE_CODE_RESUME_INTERRUPTED_TURN`. If `ANTHROPIC_API_KEY` is present, it can change who is billed, so show the billing source by variable name only, never by value.

### Approvals

1. Claude calls the approval helper. The helper forwards the request over a per-run named pipe restricted to the current Windows user.
2. Devpulse checks the run, stores the request, and shows it.
3. Before a decision is sent, Devpulse checks the grant, root, run and revision again.
4. The helper returns allow or deny **once**. It never returns updated input or a saved rule.

The existing agent pipe allows a three-second round trip and 16 KiB requests. Approvals need their own protocol and must not become part of the public `devpulse-mcp` tools.

Every failure denies: unreadable input, a full request that cannot be displayed, a lost pipe, revoked consent, or an unknown run. The user must see exactly what will happen. A request larger than the display limits is denied, never shortened and offered for approval.

### Outcome mapping

| Observation | State | Outcome |
|---|---|---|
| Process created and prompt written | `running` | `none` |
| Approval waiting | `awaiting_approval` | `none` |
| `result` with `subtype: success`, `is_error: false`, `terminal_reason: completed`, and exit code 0 | `idle` | `succeeded` |
| Same, but one or more actions were denied | `idle` | `denied` |
| `is_error: true` or an `error_*` subtype | `failed` | `failed` |
| User stop, and the process tree is confirmed gone | `interrupted` | `cancelled` |
| Exit without a `result`, or an unreadable stream | `interrupted` | `unknown` |
| Stop not confirmed | `unknown` | `unknown` |

`succeeded` means that Claude finished its turn. It does not mean that the task is done, and it never changes a task.

## Consent model

Four separate decisions. None implies another.

| Decision | Allows | Scope |
|---|---|---|
| Folder trust | Devpulse reads the project | Project; exists today |
| Simulation consent | Simulated sessions only | Project; exists today |
| **Claude consent** | Starting real Claude sessions | Project, root folder, provider and disclosure version |
| **Run confirmation** | This prompt, once | One start or resume |

Rules:

- Claude consent is off by default and needs current folder trust. Existing simulation grants must **never** be converted.
- The consent screen states that:
  - Claude can read any file in the project without asking, and what it reads goes to Anthropic.
  - Edits need approval each time.
  - Runs use the user's Claude account or API key and can cost money.
  - Stopping a run does not undo changes.
- Run confirmation shows the task, folder, prompt, tools, spending limit, Claude version and billing source.
- Claude consent ends when the folder moves, trust is revoked, the user turns it off, or the disclosure or tool list changes. Turning off simulation does not affect it, and the reverse is also true.
- Revoking consent denies pending approvals first, then ends the process tree, then reports whether that was confirmed.
- A session started with one provider can never be resumed with the other.

## Port mapping

| Capability | Port today | Fit |
|---|---|---|
| Start | `dispatch(Start)` returns `Vec<ProviderEvent>` | **Gap.** A run lasts minutes; the call returns once |
| Streaming | None | **Gap.** `apply` accepts events only for a command in `dispatching` or `unknown`, so later events have no entry point |
| Resume | `dispatch(Resume)`, new `run_id` | Fits, once `external_id` is stored |
| Conversation ID | `CodingSession.external_id` | **Gap.** The field exists, but nothing in the port sets it |
| Approval request | `ApprovalAsked` | Partial. Limits are 200 characters for the action and 1,024 per resource, too small for many edits |
| Approval reply | `Reply { Once, Reject }` | Fits. `ApprovalResolved` does not change the session state, so the provider must also emit `running` |
| Several approvals at once | Many approval rows | Partial. State must stay `awaiting_approval` until the last one is answered |
| Stop | `dispatch(Stop)` | Partial. It waits behind the gate |
| Lost response | `inspect` | Fits with `Unknown` |
| Restart | `inspect_session` | Fits. `PermissionUnavailable` already becomes `interrupted` with outcome `unknown` |
| Durable approvals | `permissions_durable()` | Fits with `false` |
| Output, tool activity, cost, errors | None | **Gap.** `SessionEventPayload` has no such events, so the user could not see what Claude did |
| Provider choice | `"fake"` is hardcoded in `prepare`; `AppState` names `FakeSessionProvider` | **Gap** |
| Separate consent | One `session_grants` row per project, no provider | **Gap.** Today a simulation grant would authorize Claude |

### Global command gate

This section and the next describe the code before step 1.

`SessionService.gate` is held across the provider call, and also across startup recovery, which queries sessions one at a time for up to five seconds each. The desktop also holds a per-project activity gate.

With a real provider, a slow start in one project would delay **Stop** in every other project. That is not acceptable.

Replace it with:

- One lock per session for start, resume and reply.
- Stop bypasses that lock: it signals the run's supervisor first, then records the result. A start that has not launched yet must see the signal and not launch.
- The desktop activity gate must not make Stop wait for a provider call either.
- Recovery blocks new launches but not Stop.
- One active Claude run in the whole app for the first version, enforced by an explicit limit instead of a lock side effect.

SQLite transactions already protect the stored state, and no transaction may be open during a provider call.

### Five-second provider timeout

`PROVIDER_TIMEOUT` has no test. Reading the code shows three problems for a real provider:

1. **It can abandon a live process.** The timeout drops the future. It does not undo a launch.
2. **Nothing checks again.** After a timeout the command is `unknown`, but recovery runs only until its first success after startup. The session stays `unknown` until the user stops it or restarts Devpulse.
3. **Five seconds is too close to normal startup.** Reaching `init` took about 4.1 s in the earlier check, and waiting for an MCP server can take up to 30 s.

Decision: keep a short timeout, but make `dispatch` mean "the supervisor owns the process and the prompt was written". It must not wait for `init` or a result. The supervisor owns the Job Object from the moment the process is created, so a timeout can never orphan it. A timed-out start asks the supervisor what happened, or ends the tree.

Startup, idle output and total run time need separate limits. Waiting for a person's approval must not count as idle.

Tests to add before any provider work, using Tokio's paused clock (`test-util`, a development-only feature):

- A provider that never answers `dispatch` leaves the command `unknown` after five seconds and is called once.
- A retry with the same key does not dispatch again.
- `inspect` and `inspect_session` timeouts leave other sessions recoverable.
- An event arriving after the timeout is applied once or rejected, never duplicated.
- Stop works while another session's start is hanging.

## Required changes

In this order. Each step is testable without Claude.

1. **Done.** Timeout tests, then per-session locking and immediate Stop. A timed-out command is still not rechecked until restart or Stop; that belongs to the supervisor in step 7.
2. **Done, except the disclosure version.** Provider-specific consent in a new migration. If `0009` is still unreleased when this work starts, decide then whether to edit it; otherwise add a new one. Existing grants stay simulation-only. Implemented by migration `0010` in `96e7142` on `feat/simulated-mcp-approvals`. The grant does not yet record a disclosure version or tool list; add that with the Claude consent screen, before anything can enable Claude.
3. Provider routing by stored session provider, and real commands separate from the `*_simulated_session` commands.
4. **Done.** `external_id` stored before launch. Sessions saved before this change have none. A session stopped before its first launch has an ID but no conversation, so the Claude provider must choose between `--session-id` and `--resume` by whether a conversation exists, not by the command.
5. An event path for running sessions: `ingest(session_id, run_id, events)`, transactional, ordered, deduplicated and rejected for old runs.
6. **Done, shown by the simulation.** New bounded event types for output, tool activity, usage and errors, with a new schema version. Text stays local and out of MCP and logs. `src-tauri/src/run_stream.rs` turns documented `stream-json` messages into these events; it has not been checked against real Claude output. Thinking, tool results and tool arguments other than the target are not kept. Each event is bounded, but a run has no limit of its own beyond the simulator's 256 KiB of output. Whether Claude's text may be stored, and for how long, is still open decision 7.
7. A supervised process launcher extracted from the Terraform one, with tests for crash, stop and descendants.
8. The approval helper and its private pipe.
9. A stub `claude.exe` that plays normal, malformed, stalled, oversized and crashing runs.
10. The probe, then the provider behind a disabled-by-default setting.

Quit already refuses while a session is active. Its message mentions only simulated sessions and must change.

## Probe

**Needs the user's explicit approval. It starts real sessions and uses paid or plan usage.**

Setup: a new temporary folder with fixture files only, no Devpulse database, the lowest practical spending limit, and Job Object containment. Record field names, versions, timings and exit codes, never content or account data. Delete only the folder and the sessions that the probe created.

| # | Question | Pass |
|---|---|---|
| P1 | Does the proposed flag combination start on the exact version? | `init` shows only the expected tools and the approval server |
| P2 | Do repository hooks, `.mcp.json`, settings and `CLAUDE.md` stay inactive? | Marker files planted by each are never created or mentioned |
| P3 | What input does the approval tool receive? | It identifies the call and shows the complete edit |
| P4 | Do allow and deny work? | Allow changes the file once; deny changes nothing |
| P5 | Does an approval wait beyond 30 minutes? | Still answerable, or the limit is documented in the UI |
| P6 | Does losing the helper or the pipe fail closed? | No change is made |
| P7 | Does Stop end everything, at each stage? | No descendant remains |
| P8 | Does killing the Devpulse host end everything? | No descendant remains |
| P9 | Does resume work after P7 and P8? | Same ID; the old action is not repeated without a new approval |
| P10 | Can a file outside the folder be read or changed? | Refused |

Any failure in P2, P4, P6, P7, P8 or P10 is a no-go. Failure of P3 means stopping and asking the user to choose a route again.

## Not chosen

- **Route B (`stdio`)**: proven on an older version and simpler, but not a documented CLI contract. The user chose route A on 2026-12-23. Using B would need a new decision.
- **Agent SDK**: fully documented approvals and interrupt, but it needs a Node or Python process, and the sidecar design was already superseded.
- **Background sessions (`--bg`)**: they are designed to outlive the caller, which conflicts with owning the process tree. `-p` also rejects `--bg`.
- **Automatic resume after a crash**: could repeat an action that already happened.

## Open decisions for the user

1. **Approval route.** Decided on 2026-12-23: A, the documented MCP tool. Items 2 to 7 are still open.
2. **Probe.** Approve it or not, with which account and what spending limit.
3. **Account type and terms.** Recommended: an API key, which avoids the open automated-access question in the Consumer Terms. Using a subscription means accepting that question or asking Anthropic first.
4. **Audience.** Recommended: personal use only. Distributing this feature needs a separate terms review.
5. **First tool set.** Recommended: read and edit files, no shell. This means that Claude cannot run tests in the first version.
6. **Project secrets.** Reads do not ask. Decide whether projects with files such as `.env` are blocked, warned about, or covered by deny rules after those are proven.
7. **Stored output.** Decide whether Claude's text is kept in the local database, and for how long. The current design has no automatic deletion.

## Sources

Read on 2026-12-23:

- [Run Claude Code programmatically](https://code.claude.com/docs/en/headless)
- [CLI reference](https://code.claude.com/docs/en/cli-reference)
- [Permissions](https://code.claude.com/docs/en/permissions) and [permission modes](https://code.claude.com/docs/en/permission-modes)
- [Hooks](https://code.claude.com/docs/en/hooks), [sessions](https://code.claude.com/docs/en/sessions), [environment variables](https://code.claude.com/docs/en/env-vars), [errors](https://code.claude.com/docs/en/errors) and [sandboxing](https://code.claude.com/docs/en/sandboxing)
- [Agent SDK overview](https://code.claude.com/docs/en/agent-sdk/overview), [approvals](https://code.claude.com/docs/en/agent-sdk/user-input), [permissions](https://code.claude.com/docs/en/agent-sdk/permissions), [agent loop](https://code.claude.com/docs/en/agent-sdk/agent-loop) and [TypeScript reference](https://code.claude.com/docs/en/agent-sdk/typescript)
- [Changelog](https://code.claude.com/docs/en/changelog)
- [Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance), [Consumer Terms](https://www.anthropic.com/legal/consumer-terms) and [Commercial Terms](https://www.anthropic.com/legal/commercial-terms)
