# Devpulse MCP v1 for Dots

## Goal

A Dot can answer “Which of my Devpulse projects need attention?” using the same latest observations shown in Devpulse. A successful call from an actual Dot in the intended ChatGPT account or workspace is a release requirement.

## First milestone: prove the connection with dummy data

Test a private connection using [OpenAI Secure MCP Tunnel](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels), with one tool returning a synthetic project and timestamp. Verify that the intended account or workspace can configure the custom plugin, that the Dot can discover and invoke the tool, and that the tool response is visible to that Dot. A successful call from a regular ChatGPT conversation or Codex does not pass this test. If the Dot cannot use the connection, record the blocker and stop before exposing project data. Do not fall back to publishing the desktop service on the internet.

## Proposed approach

- **Private tunnel to the Windows app (recommended):** Devpulse serves a narrowly scoped, authenticated MCP interface from the running app. The tunnel client reaches it locally. It requires the Windows host, app, and tunnel to be running, but needs no public listener on the machine.
- **Hosted status mirror (deferred):** Retaining snapshots off-device could serve last-known status while Windows is offline. That would add storage, synchronization, retention and access-control responsibilities before we know whether they are needed.

## Tools

| Tool | Response |
| --- | --- |
| `list_projects` | Opaque IDs and display names for projects the user has explicitly shared. |
| `get_project_status(project_id)` | Latest Git snapshot summary, local monitor health summary, and Terraform root-check status. Each signal includes its observation time, distinguishing missing, stale, and unavailable data from healthy data. |

Use the existing app state rather than launching checks from a tool call. The Terraform summary lives in the running Devpulse process; do not change its persistence for MCP v1. If the Windows app or tunnel is offline, the Dot cannot retrieve new reports and must treat the connection as unavailable.

## Sharing and boundaries

- Off by default. Sharing with agents requires both a trusted folder and explicit project opt-in. Turning off sharing or revoking folder trust blocks future reads. An unknown or unshared ID returns the same generic error.
- Start private and scoped to the intended owner or workspace. Treat tunnel access and Devpulse project sharing as separate controls. Shared summaries leave the device when a Dot requests them; revocation does not retract previous responses.
- Allowlist returned fields. Do not expose absolute paths, URLs, raw Git output, process details, logs, notes, environment variables, credentials, file contents, or Terraform state and plans.
- No writes, arbitrary paths, shell commands, live refreshes, inbound public listener, or offline cloud mirror in v1.

## Acceptance

After the dummy-data milestone, a Dot can discover the two tools and see accurate timestamps for an explicitly shared fixture. Another fixture remains invisible and inaccessible by direct ID. Revoking sharing blocks subsequent reads; scopes never expand on restart. Old observations are identifiable, and stopping the local connection does not make failed or missing data look healthy.
