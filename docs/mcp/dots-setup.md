# Devpulse Dots compatibility test

This is a synthetic compatibility test, not the Devpulse integration. The disposable server reads no Devpulse files or database, listens only on an authenticated Windows loopback endpoint, and exposes one tool.

## Local verification

- Windows x64; official Rust MCP SDK (`rmcp`) 3.14.0; Streamable HTTP with JSON responses; OpenAI tunnel-client 0.0.23, downloaded from the [official release](https://github.com/openai/tunnel-client/releases/tag/v0.0.23) and checked against its published SHA-256 digest.
- Verified locally: missing or incorrect key rejected, unexpected Host and Origin rejected, unknown route rejected, authenticated initialization and discovery succeeded, and the tool returned the exact fixture below.
- **Direct tunnel test: not run.** See the personal Dot result below for verified task-level access through local Codex.

## Operator steps

1. In [OpenAI Platform Tunnels](https://platform.openai.com/settings/organization/tunnels), create a private test tunnel for the intended ChatGPT workspace. Obtain a restricted **runtime** API key for that tunnel. Do not put the key in chat, a command, or a file. Confirm workspace association and permissions against the [Secure MCP Tunnel documentation](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels).
2. On the Windows host, run the disposable `start-probe.ps1` launcher from PowerShell. Enter the test tunnel ID and runtime key only at its local prompts. The launcher supplies the runtime key and a separate generated probe key to its child processes, runs `doctor`, and, if that succeeds, starts the tunnel. Keep the terminal open.
3. In ChatGPT **Plugins → Add custom MCP server**, select **Tunnel** and the same private test tunnel. Use the intended Dot, not a regular chat, and ask: “Use the Devpulse probe plugin to call `devpulse_probe`. Show the exact structured result.”
4. Compare the result to the fixture. If the plugin option is absent or the Dot cannot invoke the tool, record the non-secret error and stop before enabling project data. After the test, stop the launcher, disconnect the test plugin, and revoke any test-only runtime key that is no longer needed.

## Expected fixture

```json
{
  "project": "example-project",
  "observed_at": "2026-12-14T00:00:00Z",
  "status": "synthetic"
}
```

For the end-to-end result, record only the date, tool name, success or sanitized blocker, and versions. Do not record keys, tunnel IDs, workspace IDs, or production project identifiers.

## Personal Dot: local Codex test

This separately tests whether the Dot can delegate an MCP call to Codex on a connected Windows computer. It does not test a direct tool call in Dot chat and does not need a tunnel or API key. The disposable probe supports `--stdio`, which exposes the same synthetic fixture without opening a port.

1. If the computer is not already connected to the Dot, review **Dot profile → Computers** in the Windows ChatGPT app. [OpenAI's local access instructions](https://help.openai.com/en/articles/20001530-getting-started-with-your-dot) describe the access this grants and how to revoke it.
2. In Codex, open the designated disposable test folder as a local project. Review its project-scoped `.codex/config.toml`, which enables only `devpulse_dots_probe`. Trust that folder only if prompted. Do not open the Devpulse repository for this test.
3. From the personal Dot, ask it to start a **local Codex task** on the connected Windows PC in that test folder, call `devpulse_dots_probe` → `devpulse_probe`, and return the tool's actual response. If the tool cannot be found, record the error; do not substitute a shell command or invent the fixture.
4. Check the delegated task's activity for a real MCP call and compare its response to the expected fixture above. A direct local protocol test or a manually started Codex chat is not enough to pass the delegated-access test.

If the task reports an unknown MCP server, run `codex mcp get devpulse_dots_probe` from the disposable project's root. It must report `enabled: true` and `transport: stdio` before retrying the Dot. The same probe and configuration were not found in an isolated, untrusted Codex profile and were found after trusting the exact disposable folder. If local discovery succeeds but the Dot still reports an unknown server, record the delegated task's selected environment and project folder separately.

**Observed result (2026-12-14):** The project-scoped probe worked locally but was unavailable to the delegated task. With a temporary user-level Codex registration, the personal Dot's delegated Windows task returned the exact fixture as MCP `structuredContent` with `isError: false`. The temporary user-level entry was removed and verified absent outside the test project. No tunnel was used. This validates Dot-to-local-Codex delegation, not direct tool calls in Dot chat.

## Verify the Devpulse implementation with a Dot

Use a disposable Windows app instance with synthetic project folders. Quit the normal Devpulse instance through its tray menu, or use a build with a distinct app identifier. Set an absolute scratch `DEVPULSE_DATA_DIR` and a new UUID for `DEVPULSE_AGENT_INSTANCE` before launching that desktop instance. Register the matching helper under a separate, temporary Codex name:

```powershell
codex mcp add devpulse_fixture --env "DEVPULSE_DATA_DIR=$env:DEVPULSE_DATA_DIR" --env "DEVPULSE_AGENT_INSTANCE=$env:DEVPULSE_AGENT_INSTANCE" -- "C:\path\to\devpulse-mcp.exe"
```

In the scratch app, add two fixtures, trust both, and share only the first from **Overview**. From your personal Dot, request a new local Codex task on the connected Windows PC. Have it call `list_projects` and `get_project_status` through `devpulse_fixture`. Confirm the shared fixture is readable and the other is denied by direct ID. Revoke sharing and verify a fresh call is denied. Restart the scratch desktop to check that access does not return, then stop it and confirm the helper reports unavailable. Inspect task activity for actual MCP calls; don't substitute shell commands.

After verification, remove the temporary entry with `codex mcp remove devpulse_fixture`. Test observations may leave the computer through the Dot, so do not use real project data in this fixture.
