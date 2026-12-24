# DevPulse Claude provider: MCP first, Agent SDK follow-on

**Decision (2026-12-23):** Use the documented MCP permission-prompt route for the CLI pilot. Keep the Claude Agent SDK as a separate follow-on. Do not use the undocumented stdin permission control protocol. This addendum resolves the approval-route question in [the provider design](../specs/2026-12-23-claude-provider-design.md) only. It does not authorize a live probe, spending, disclosure of project contents, or rollout.

## Phase 1 — Documented MCP approvals, tested without Claude

- [ ] Close any remaining native simulation checks before enabling a real adapter. Preserve the DevPulse-owned task/session split, SQLite history and approval inbox. Keep Tsukuru runnable; history import and retirement remain separate.
- [ ] In the Rust session core and SQLite adapters, test provider-specific opt-in, bounded streaming events accepted for the current run only, durable deduplication, and fail-closed crash recovery. Simulation consent must not authorize a real run. Stop must not wait behind an unrelated start.
- [ ] In the Tauri runtime and local helper, connect a restricted, supervised CLI-shaped stub to the private approval transport. Bind decisions to the provider, project, run, request and revision. Allow once or decline; never grant permanent approval. Missing approval UI, lost connection, expired or stale request, revoked trust and Stop must deny or invalidate the action. Keep credential and transcript data out of MCP responses and logs. Do not enable shell tools or inherited project hooks/plugins/MCP during the pilot.
- [ ] Verify with isolated fixtures: approve once edits a fixture once; deny edits nothing; malformed or duplicate input is rejected; restart never replays an approval; Stop works during stalled startup and pending approval; no owned child remains. Keep the adapter disabled pending verification.
- [ ] Present a separate live probe request with billing source, explicit spend cap and sanitized fixture scope. If approved later, run the design's P1–P10 checks on the exact CLI version before any real-project pilot. Uncertain provider state remains unknown, not succeeded. No live probe under this decision.

## Phase 2 — Plan a Claude Agent SDK adapter, not a migration rewrite

- [ ] Evaluate the supported TypeScript SDK using pinned versions in an optional supervised local helper. This is an adapter for Claude only; do not bring back Tsukuru's Go sidecar or move persistence, approval authority or project ownership out of DevPulse.
- [ ] Map the SDK's documented approval callback (canUseTool), streamed messages, session ID/resume and cancellation to DevPulse's same provider interface and event model. Treat tool allowlists, hooks and actual filesystem/process containment as separate controls; a callback is not a sandbox.
- [ ] Prefer supported API-key auth for the product integration. Define credential handling, cleanup, timeouts, retention/privacy, failure cases and packaging for Windows. Keep the CLI/MCP path and its pinned runtime intact.
- [ ] Run the same isolated provider contract suite against the SDK helper, plus compatibility and Windows cleanup checks. Compare coverage, supportability and maintenance against CLI/MCP. Adopt the SDK only after explicit review and parity; keep existing CLI sessions resumable via the adapter that created them. No silent migration or provider switch.

Docs: [Claude Agent SDK TypeScript reference](https://code.claude.com/docs/en/agent-sdk/typescript), [tool approvals](https://code.claude.com/docs/en/agent-sdk/user-input), [SDK overview and authentication](https://code.claude.com/docs/en/agent-sdk/overview).
