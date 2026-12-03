# Phase 5: Windows Installers Implementation Plan

> **For agentic workers:** Use superpowers:executing-plans or superpowers:subagent-driven-development to execute this plan after approval. Check off steps only after recording the result.

**Goal:** Build an unsigned Devpulse Windows x64 installer and prove that a fresh install, an in-place upgrade, and a normal uninstall behave as expected in a disposable Windows environment.

**Architecture:** Keep Tauri's existing NSIS target and per-user install model. Build the release from locked dependencies on Windows, then test the resulting executable independently of the development environment.

**Tech stack:** Tauri CLI 2.12.6, Rust MSVC, pnpm 11.9.0, Windows x64, NSIS, WebView2, SQLite.

**Status:** Both unsigned installers built successfully. Fresh-install, WebView2 bootstrap, upgrade, and uninstall/reinstall checks still require a disposable Windows x64 guest. Neither installer was run on the build host.

## Global constraints

- Preserve product name `Devpulse` and bundle identifier `com.devpulse.desktop` across upgrade fixtures.
- Target only `x86_64-pc-windows-msvc` and NSIS in this phase. Do not add MSI, ARM64, a custom installer template, or offline WebView2 support.
- Keep the installer current-user only. Use Tauri's downloaded WebView2 bootstrapper if the runtime is absent; that path requires internet access.
- No signing keys, publication, release tags, automatic update, or installation on the user's host. Use a disposable Windows x64 VM and a standard local user with no provider accounts.
- Never point smoke tests at a real database or delete real user data. Do not rewrite any shipped SQLx migration.

## Review focus

| Risk | Proof required |
| --- | --- |
| A development build succeeds but cannot be installed | Produce and identify a real release NSIS setup executable in Task 1. |
| Preinstalled WebView2 hides a broken bootstrap path | Test the installed runtime case and record a separate bootstrap result or an explicit environment limitation in Task 2. |
| The upgrade removes projects, resets trust, or forks into a second install | Install an older same-identity build and compare its fixture data against the upgraded installation in Task 3. |
| An open tray instance holds the executable or database during upgrade | Exit through the tray, verify the process has stopped, then upgrade in Task 3. |
| Uninstall removes app data or leaves a broken reinstall | Verify binary removal and retention of the isolated fixture database in Task 4. |

## Task 1: Produce the unsigned installer

**Files:** Read `src-tauri/tauri.conf.json`, `package.json`, `pnpm-lock.yaml`, and `Cargo.lock`. Update release instructions in `README.md` only after this procedure has been verified. Preserve the current debug job in `.github/workflows/ci.yml`.

- [x] In separate Windows x64 source snapshots, record the source ref, Node and Rust versions, `pnpm --version`, and `pnpm tauri --version`. Build the older fixture from `3ebf48f` at `0.1.0`, with migrations 1 and 2. Build the candidate at `0.1.1` with aligned Tauri, package, workspace, and Cargo lock versions.
- [x] Run from each source snapshot:

  ```powershell
  pnpm install --frozen-lockfile
  pnpm typecheck
  pnpm test
  cargo test --locked --workspace
  node ./node_modules/@tauri-apps/cli/tauri.js build --ci --target x86_64-pc-windows-msvc --bundles nsis --no-sign -- --locked
  ```

  Stop on a nonzero exit code. Invoke the pinned Tauri entry point directly because the pnpm package-script wrapper strips the `--` separator before Cargo's `--locked`. Point `CARGO_TARGET_DIR` at a distinct, empty, absolute scratch directory per source checkout before building. Expect exactly one `*-setup.exe` under that directory's `x86_64-pc-windows-msvc/release/bundle/nsis/`. Record the path, file size and SHA-256 with `Get-FileHash -Algorithm SHA256 -LiteralPath $installer`. Confirm the artifact is unsigned with `(Get-AuthenticodeSignature -LiteralPath $installer).Status` and that build/test steps did not change either lockfile. The checksum identifies the exact tested file; this does not claim bit-for-bit reproducibility.
- [x] Keep both builds and checksums as local verification artifacts. The optional CI artifact job is deferred; no release or publishing action ran.

## Task 2: Test the fresh install

**Consumes:** The candidate setup executable and SHA-256 from Task 1. **Produces:** A fresh-install result independent of the upgrade result.

- [ ] Boot a clean Windows x64 VM with a standard local user, no Devpulse install and no Devpulse data. Verify the artifact checksum before running it. Install through the normal UI; record whether a publisher warning or site policy blocks the unsigned artifact. Do not disable Windows protections to proceed.
- [ ] Launch Devpulse from the Start menu without Node, Rust, or the source checkout. Confirm the main window, empty project selector, and tray launch. Close the window and reopen it from the tray; then exit using the tray's Quit action. No source files or credentials should be needed to open the app.
- [ ] Record whether the VM already had WebView2. If a clean VM without WebView2 can be obtained safely, confirm the candidate installs the runtime and launches online. If no such VM is available, mark the bootstrap path unverified; do not remove WebView2 from a shared or host system.

## Task 3: Test the real upgrade and migration

**Consumes:** Both verified setup executables from Task 1. **Produces:** An upgraded fixture database for the uninstall test.

- [ ] In a separate VM snapshot or standard local VM user, install the `0.1.0` baseline. Use a new directory outside the installation location for all fixture data. Run the installed application from PowerShell with an absolute `DEVPULSE_DATA_DIR` pointing at that directory. Register a disposable Git repository, trust it, and save one snapshot; record its name, trust state and snapshot. Git may be installed in this VM for the fixture after Task 2. Quit through the tray and confirm the installed process has stopped before creating a backup of the fixture database.
- [ ] Run the candidate installer with the same user and install mode. Verify Windows lists one Devpulse installation at the candidate version. Launch the installed executable with the same `DEVPULSE_DATA_DIR`. Confirm the project, trust and snapshot persist; open Deployments, Monitoring and Terraform and verify their empty-history states load without errors. Capture one new Git snapshot to prove the migrated database remains writable, then quit the app.
- [ ] On a copy of the fixture database, use SQLite to confirm `PRAGMA integrity_check;` returns `ok` and `SELECT version, success FROM _sqlx_migrations ORDER BY version;` reports all the versions present in the candidate's migration directory as successful. Confirm the original backed-up fixture still contains only the baseline's migrations. Do not run the old executable against the upgraded database.

## Task 4: Test uninstall and retention

**Consumes:** The upgraded installation and test data from Task 3.

- [ ] In the disposable VM only, launch the upgraded app once without `DEVPULSE_DATA_DIR`, register a second disposable Git folder, then exit. Confirm that its database exists at `%LOCALAPPDATA%\Devpulse\devpulse.db` in the VM user's profile. This covers the default path as well as the override used in the upgrade test.
- [ ] Uninstall through Windows Settings while Devpulse is stopped. If a data-removal option is shown, leave it unchecked for this acceptance case. Verify the app entry and installed executable are gone, the test repositories are intact, and both fixture databases still exist at their original paths.
- [ ] Reinstall the candidate. Open it without the override and confirm that the default-path fixture appears. Exit and reopen with the sandbox data path; verify the original and post-upgrade snapshots still appear. If uninstall retention fails, stop and document the observed behavior rather than deleting or restoring any real data.
- [ ] Record the build details, checksums, and pass/fail/not run for fresh install, runtime bootstrap, upgrade/migration, uninstall, and reinstall in the Phase 5 evidence. Only describe a scenario as verified once it ran. Keep signing and distribution as separate work.

## References

- [Tauri Windows Installer guide](https://v2.tauri.app/distribute/windows-installer/)
- [Tauri CLI build reference](https://v2.tauri.app/reference/cli/#build)
- [Tauri bundle configuration reference](https://v2.tauri.app/reference/config/#windowsconfig)

## Execution evidence

Build environment: Windows x64, Node 24.22.1, pnpm 11.9.0, Rust 1.100.0 (MSVC), Tauri CLI 2.12.6. The baseline was a source export of `3ebf48f`. The 0.1.1 candidate used a filesystem snapshot of the uncommitted worktree with a SHA-256 source manifest. Both used separate target directories; neither lockfile changed during checks or packaging.

| Artifact | Bytes | SHA-256 | Source checks |
| --- | ---: | --- | --- |
| `Devpulse_0.1.1_x64-setup.exe` | 3,980,138 | `09454d7956ee0f2b01f8fa82c16110bbccc3e8a1310fd802ff96cc6dee5d7581` | 80 Rust, 28 frontend tests; typecheck and rustfmt passed |
| `Devpulse_0.1.0_x64-setup.exe` | 3,491,245 | `ac0cc5c4730789966c1acd0f449c9749f40abcd85b3f41e7e3ca431c939c3109` | 29 Rust, 7 frontend tests; typecheck and rustfmt passed |

Both setup executables report `NotSigned`, contain x64 application builds, and were generated with the same bundle identifier and current-user install mode. This verifies packaging metadata, not installation behavior. Hyper-V access was denied for the build account and Windows Sandbox was unavailable, so all guest scenarios remain **not run**.
