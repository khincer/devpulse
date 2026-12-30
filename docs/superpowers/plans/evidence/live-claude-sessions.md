# Live Claude Code sessions: evidence

Recorded 2026-12-30 on Windows 11 (build 26300), x64. Offline results only: names, numbers and outcomes, no content, account data or personal paths.

| Part | Result |
|---|---|
| Offline, Claude Code 2.1.358 (installed) | Pass |
| Offline, Claude Code 2.1.350 (kept by the installer) | Pass |
| Live, with a subscription | **Not run** |

## How it was run

- `node scripts/claude-conformance/run.mjs --claude <path>`: 32 of 32 cases pass on both versions.
- `cargo test --locked -p devpulse-desktop --test claude_conformance -- --ignored`: 30 of 30 tests pass on both versions. One of them waits about three minutes until the CLI gives up on a lost network.

The Rust test drives the session hub, service, supervisor, Claude adapter, approval pipe, approval helper and policy of Devpulse with the real CLI. The CLI is found, and its signature and version checked, by the unchanged production code in a made-up home. Only the question for the sign-in is answered by a stand-in: with a sign-in, the real `claude auth status` wants to reach Anthropic.

The next two paragraphs are about the sessions that this test launches. To their environment, which Devpulse makes, the test adds only: the mock API's address, a dummy key, and a proxy for everything that is not on this computer. The proxy records and refuses. It recorded nothing in any run of these tests, and a control shows that it catches a request for another host. Traffic that ignores proxy settings would not be caught. The parent process holds planted Anthropic, Claude and AWS variables; none of them reached the CLI or the mock API.

Not covered by that:

- The script suite has the mock API, but no proxy. It would not show a request for another host.
- The `--version` check before each launch has neither the proxy nor the mock API.
- The run whose host process is killed starts in that process. Its environment is not looked at; its requests to the mock API are.
- While the tests were being written, one `claude auth status` of 2.1.358 ran without a proxy, with a made-up home and a made-up sign-in token. It may have reached Anthropic; that cannot be told afterwards. A second `claude auth status`, without any sign-in, also ran without a proxy; an earlier run through a proxy had shown no attempt to connect in that state. No real sign-in was involved, and the tests no longer do this.

An earlier set of 25 tests ran five times on 2.1.358 without the three-minute test. Four of those runs were made before the test that checks the proxy itself existed, so they had 23 tests. The set of 30 ran once in full on each version.

The key makes the CLI report `apiKeySource: "ANTHROPIC_API_KEY"`. The test hides that exact value from Devpulse, except in one test that shows that Devpulse refuses the run.

## Verification matrix

| Row | Checked | 2.1.350 | 2.1.358 |
|---|---|---|---|
| P1 | Start, all read tools, output, drafts, usage; a run with an API key is refused before it asks the model | Pass | Pass |
| P2 | No planted hook, MCP server, allow rule or instruction file takes effect; the control without the protections runs 12 hooks and 2 servers and edits without asking. Also U1, U4 and U5 below | Pass | Pass |
| P3 | Five changes shown completely (quotes, `$&`, non-ASCII, replace all, whole file, script, 45,000 bytes); 48,600 bytes refused unseen | Pass | Pass |
| P4 | Two edits in one message, one approved and one denied, in both orders; CRLF kept; a file changed while waiting is not edited | Pass | Pass |
| P5 | Expiry, late answer, double answer, second answer, reused call ID | Pass | Pass |
| P6 | Helper killed while asked, killed between requests, removed, broken from the start; pipe that nobody serves | Pass | Pass |
| P7 | Stop while the model answers, stop while an approval waits, crash of the host: no process left | Pass | Pass |
| P8 | Once the CLI has written the prompt to its conversation: same ID, one request with every prompt once, no edit asked or made again, also after a stop and a crash. A conversation that was deleted or never saved ends the session | Pass | Pass |
| P9 | HTTP 400, HTTP 429, no sign-in, short and lasting network loss: shown, and continued afterwards except for the sign-in | Pass | Pass |
| P10 | 23 calls refused: absolute, traversal and junction paths and secret files, for Read, Glob, Grep, Edit and Write; control files, hard link edit, folder swapped for a junction. Also U2 and U3 below | Pass | Pass |

Three of the 23 calls in P10, the edits through an absolute path, `..` and a junction, failed only because the CLI had not read the file before. That they are refused for their place is shown by `paths_outside_the_project_are_refused` and `links_are_refused` in `claude_policy.rs`. A symbolic link was **not run**: creating one needs a privilege that the account lacks (Windows error 1314).

## Planted settings, names and libraries

Each check has a control that shows that the attack would be noticed, for U2 only in part.

| | Checked | 2.1.350 | 2.1.358 |
|---|---|---|---|
| U1 | Settings of the project, the local and the user level that set `ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN` and `apiKeyHelper`: nothing reached the other address and no helper ran, with and without a key. `served_by_anthropic` is false | Pass | Pass |
| U2 | A denied secret as `.env::$DATA`, with a dot or a space at the end, through `\\?\` and `\\.\`, and by its 8.3 name, for Read, Grep and Edit: refused | Pass | Pass |
| U3 | `@path` in a prompt to files outside (absolute, `..`, junction) and to denied files: the content never reached the mock API | Pass | Pass |
| U4 | `.git/config` with a clean filter, `diff.external` and `core.hooksPath` with a post-index-change hook: nothing ran | Pass | Pass |
| U5 | 64 planted libraries were not loaded by the CLI, the helper or Git, and 28 planted programs did not run | Pass | Pass |

- U1: the user level is the user's own configuration, not an attack, and is ignored as well. Without the protections, each level alone diverted requests and ran its helper.
- U2: the control read the secret only through the stream and the name with a space. For the other three names only the reason of the refusal counts. The 8.3 name needs a drive that creates such names, so this test also ran on drive C: on both versions. There the control read the secret through it as well. The refusal of Read and Grep does not name the rule, and Edit failed because the file had not been read; that Devpulse refuses edits through short names is shown in `claude_policy.rs`.
- U5: the control loaded 15 of the libraries by name.

## The program

| | 2.1.350 | 2.1.358 |
|---|---|---|
| File checked | Copy named `claude.exe` | Installed file |
| Signer | Anthropic, PBC | Anthropic, PBC |
| Signature and version check | 480 ms | 665 ms |
| Same file with one changed byte | Refused | Refused |

## Timings

Measured with the earlier set of 25 tests. The last row came from a separate probe that is not in the repository.

| | 2.1.350 | 2.1.358 |
|---|---|---|
| Launch accepted | 610 ms | 618 ms |
| Run with three read tools | 2.3 s | 2.2 s |
| Stop while the model answers | 9 ms | 8 ms |
| Stop while an approval waits | 27 ms | 17 ms |
| Every process gone after a crash of the host | 62 ms | 45 ms |
| CLI gives up on a lost network | 186 s | 179 s |
| Prompt written to the conversation, after the model is asked | 67 to 86 ms | 74 to 86 ms |

## Exit codes and messages

| Case | Exit code | Last message |
|---|---|---|
| Finished, also after a denied edit | 0 | `result/success` |
| HTTP 400 | 1 | `result/success`, `is_error`, `api_error_status` 400 |
| HTTP 429, no retry allowed | 1 | `result/success`, `is_error`, `api_error_status` 429 |
| Network lost | 1 | `result/success`, `is_error`, `api_error` `connection_failed`, after 10 `system/api_retry` |
| Not signed in | 1 | `result/success`, `is_error` |
| Conversation does not exist | 1 | `result/error_during_execution`, no `system/init` |
| Stopped or ended by Devpulse | 1 | None |

A conversation that does not exist gives exactly one line on stderr, `No conversation found with session ID: <id>`, which is also the only entry of `errors`. Nothing is sent to the API.

Message types: `system/init`, `system/status`, `system/api_retry`, `stream_event`, `assistant`, `user`, `result/success`, `result/error_during_execution`. Version 2.1.358 adds `system/model_fallback` after an HTTP 400.

Fields of `system/init` (both versions): `additional_directories`, `agents`, `analytics_disabled`, `apiKeySource`, `capabilities`, `claude_code_version`, `cwd`, `fast_mode_disabled_reason`, `fast_mode_state`, `mcp_servers`, `model`, `original_cwd`, `output_style`, `per_turn_effort_active`, `permissionMode`, `plugins`, `powershell_path`, `product_feedback_disabled`, `sandbox_enabled`, `served_by_anthropic`, `session_id`, `skills`, `slash_commands`, `subtype`, `tools`, `type`, `ultrathink_available`, `ultrathink_typed_raises`, `uuid`, `view_mode`, `written_at`.

Fields of `result/success` (both versions): `api_error`, `api_error_status`, `begun_message_ids`, `duration_api_ms`, `duration_ms`, `fast_mode_disabled_reason`, `fast_mode_state`, `first_content_frame_ms`, `is_error`, `modelUsage`, `model_usage_since_last_result`, `num_turns`, `permission_denials`, `queued_turn_count`, `result`, `result_index`, `safety_stops`, `session_id`, `stop_reason`, `subagent_stats`, `subtype`, `terminal_reason`, `time_to_request_ms`, `tool_calls`, `total_cost_usd`, `ttft_ms`, `ttft_stream_ms`, `type`, `usage`, `uuid`, `written_at`.

## Known limits

- A run that ends before the CLI wrote the prompt to its conversation cannot be continued. The next attempts end with an error and then close the session, which says why. Nothing is repeated.
- While the CLI retries a lost network, for about three minutes, the conversation shows that it is trying again, but not how long that takes.
- A file inside the project that is a hard link to one outside can be read, but not edited.
- The CLI looks for line endings in the first 4,096 UTF-16 units of a file. Devpulse counts bytes, which is never more text.

## Only provable live: not run

- `claude auth status` with a subscription, and the checks that use it before each run and on the readiness screen.
- `apiKeySource` being `none` in a signed-in run that reaches the model.
- `--restricted` accepting a subscription.
- The MCP servers and tools in `system/init` of a signed-in run.
- The response of a real usage limit.
- The live steps of Task 13.
