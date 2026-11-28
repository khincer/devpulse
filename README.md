# Devpulse

Devpulse is a local-first Windows workbench for Git projects. Register a folder, grant trust when you want Devpulse to run Git there, and compare snapshots without leaving the desktop app.

## Run Devpulse

Use Windows with MSVC C++ Build Tools and WebView2, stable Rust, Node.js 24, pnpm 11.9.0, and Git on PATH.

```powershell
pnpm install --frozen-lockfile
pnpm tauri dev
```

From the window, choose **Add folder** to register a Git worktree. Registration does not run Git. Grant trust only to folders whose code and configuration you trust, then capture a snapshot. Revoke trust to stop later captures without removing history.

Devpulse attempts a snapshot every five minutes for trusted projects, with backoff on failures. Git ahead and behind counts reflect local tracking refs; Devpulse does not fetch or treat a missing ref as zero drift. Closing the window leaves Devpulse in the system tray. Use **Show / Hide**, **Refresh All**, and **Quit** from the tray menu.

## File tree

```text
devpulse/
├── crates/
│   ├── devpulse-core/        # Domain, ports, trust gate, scheduler, and snapshot logic
│   └── devpulse-adapters/    # Git, local inspection, and SQLx SQLite implementations
│       └── migrations/      # Database schema and versioned changes
├── src/                    # React desktop workbench
│   ├── ProjectOverview.tsx  # Git status, snapshot history, and comparisons
│   ├── Inspection.tsx       # CLI inventory and masked environment summaries
│   └── bindings.ts          # Generated TypeScript commands and events
├── src-tauri/               # Tauri host and desktop configuration
│   ├── src/                 # IPC commands, tray, single instance, and refresh driver
│   └── capabilities/        # Webview permissions
├── .github/workflows/       # Windows build and test checks
├── docs/superpowers/plans/  # Phase 1 scope and verification checklist
├── Cargo.toml               # Shared Rust workspace configuration
└── package.json             # Frontend tools and commands
```

The core does not import Tauri, SQLx, or Git process code. The native host manages one shared project service. It keeps the SQLite database and rolling logs under `%LOCALAPPDATA%\Devpulse\`; repository files are not used to store Devpulse state. SQLite retains the latest 100 snapshots per project. The environment view lists variable names and whether a value is present, never the value itself. The CLI inventory does not check provider authentication.

To test without touching your usual database, set `DEVPULSE_DATA_DIR` to an absolute scratch directory before launch.

## Verify

```powershell
pnpm typecheck
pnpm test
pnpm build
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
pnpm tauri build --debug --no-bundle
```

The debug desktop build produces `target/debug/devpulse-desktop.exe`. Regenerate `src/bindings.ts` after changing Rust IPC with `cargo run -p devpulse-desktop -- --export-bindings`. A Rust test checks that the repository bindings match the native command definitions.

See the [foundation plan](docs/superpowers/plans/2026-11-27-foundation.md) for the individual slices. Deployment history, HTTP and process monitoring, and Terraform operations are later phases.
