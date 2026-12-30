# Claude Code conformance suite

Checks the Claude Code behavior that Devpulse depends on. It runs the installed
`claude.exe` against a mock Messages API on `127.0.0.1`, with a dummy key and an
empty fake home. No account, model, network service or paid usage is involved.

```text
node scripts/claude-conformance/run.mjs [--claude <path>] [--case <name>]
```

Needs Windows, Node 24 and `git.exe` on `PATH`. The default CLI is
`%USERPROFILE%\.local\bin\claude.exe`.

- stdout: `{"version", "cases": [{"name", "pass", "ms"}]}`.
- stderr: `FAIL <case>: <check>`. It never quotes prompts or file content.
- Exit code: `0` if every case passed, `1` if one failed, `2` for an unknown case.

Run it again for every new CLI version, and then the same CLI through all of Devpulse:

```text
cargo test --locked -p devpulse-desktop --test claude_conformance -- --ignored --nocapture
```

`DEVPULSE_CONFORMANCE_CLAUDE` names another CLI for it. That takes about four minutes, most of them
in the one test that waits until the CLI gives up on a lost network. Add the version to
`VERIFIED_VERSIONS` in `src-tauri/src/claude_readiness.rs` first, because Devpulse starts no other.
Commit that only if both pass.

## Files

| File | Purpose |
|---|---|
| `run.mjs` | Launch profile, environment, cases and runner |
| `mock-api.mjs` | Scripted streaming `/v1/messages` |
| `approver.mjs` | MCP stand-in for the approval helper |
| `fixture.mjs` | Project with planted configuration, fake home, outside folder |
| `serve.mjs` | Serves the mock API and the fixture to the Rust test |

## Isolation

- The CLI gets only the variables Devpulse will pass, with every home variable
  and the temporary folder pointing into the fake home. `ANTHROPIC_BASE_URL` and `ANTHROPIC_API_KEY` are
  added for the test. Node would also add `LOGONSERVER`, `USERDOMAIN` and
  `USERNAME` on Windows, so the runner removes them from its own environment.
- Fixtures are built in `.conformance-runs/` at the repository root (ignored by
  Git) and removed after the run.
- A launch that takes over 45 seconds has its process tree killed by ID.

## The checkout must be outside your user folder

The E3 control needs a default launch to load the fixture project's `CLAUDE.md`.
That happened with fixtures on another drive and not with fixtures under the user
folder; the reason is unknown. Under the user folder, `e3_profile_loads_no_claude_md`
fails on its control instead of passing without proof.

## Programs planted in a project

A run works inside the project, where Windows can look for a program such as `git`
before it looks at `PATH`. `planted_programs_in_the_project_never_run` plants 20
such programs and expects none to run, with and without
`NoDefaultCurrentDirectoryInExePath=1`. Devpulse sets that variable in any case.
The programs are built with the C# compiler of Windows, or with `rustc`. Without
either, the case fails, because nothing was proven.

## What the adapter copies from here

`src-tauri/src/claude_provider.rs` uses `PROFILE` and `DENY_RULES`, and Rust tests compare
both. Change them here first and run the suite.

`every_deny_rule_protects_its_files_in_any_letter_case` leaves out one rule at a time, so each
one is shown to protect its own files. The CLI ignores letter case: `.ENV` is refused as well,
whether the file or the request is spelled that way.

`a_helper_that_died_between_requests_is_started_again` shows why Devpulse reads failed
permission calls in the output: if the helper cannot be started again, the edit fails but the
run still ends as a success.

## What the policy relies on

`src-tauri/src/claude_policy.rs` offers a change only if its request says exactly what is
written. These cases compare the bytes on disk:

- `an_edit_keeps_windows_line_breaks`: the request uses `\n`, and the file keeps `\r\n`. The CLI
  looks only at the start of the file: its first `\r\n` must end within 4,096 UTF-16 units. That
  is never more than 4,096 bytes, which is what the policy counts.
- `an_edit_can_change_every_line_break`: otherwise, and in files with mixed line breaks, an edit
  can rewrite line breaks far away from it. The request does not say so.
- `a_write_sets_the_line_breaks_it_is_given`: also over a file that had others.
- `trailing_spaces_are_removed_before_asking`: except in Markdown. The request already has the
  text that is written.
- `an_edit_can_differ_from_its_request`: removing text can also remove the line break after it,
  or leave some matches; straight quotes match curly ones; a byte order mark stays.

## Not covered

`E21` (`claude auth status`) has no case. Nothing here covers a signed-in
subscription.
