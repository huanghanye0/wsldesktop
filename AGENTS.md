# AGENTS.md

Windows 10/11 (including Windows Home, `x86_64-pc-windows-msvc` primary, `aarch64`-compatible source) native desktop client for **WSL Distro** and Microsoft **WSLC** (`wslc >= 3.0.1`, baseline `3.0.5`), built with Rust edition 2024 and `gpui-kit`.

## Workflow & Verification

1. Create a dedicated task branch before editing project files.
2. Implement, review, and pass every PR CI gate before committing:

   ```powershell
   cargo fmt --check
   cargo clippy --workspace --all-targets --locked -- -D warnings
   cargo test --workspace --locked
   python scripts/check_workspace_deps.py
   python -m unittest discover -s scripts -p 'test_*.py'
   ```

3. Merge the completed branch into `main`, commit the merge, and push `main` to `origin`.
4. Close the corresponding GitHub issue with a completion note linking the merged commits, validation results, and any remaining limitations.

- **Live host smoke (opt-in only)**: Run from a non-elevated terminal only with explicit operator approval; keep native sandbox and live host validation separate from ordinary tests.

  ```powershell
  $env:WSLDESKTOP_LIVE_SMOKE = '1'
  try {
      cargo test -p wsldesktop-adapters --test live_smoke --locked -- --ignored --nocapture --test-threads=1
  } finally {
      Remove-Item Env:WSLDESKTOP_LIVE_SMOKE
  }
  ```

## Context Pointers

Read the matching source before acting on that branch:

- **Code navigation**: When `.codegraph/` exists, use `codegraph_explore` (or `codegraph explore "<query>"`) before grep/find or raw reads; fall back if unindexed. Track only `.codegraph/.gitignore` in git.
- **GPUI architecture & testing**: Load the `gpui-kit` skill before architecture, state-ownership, GPUI mechanics, or headless UI test work.
- **UI layout, styling & copy**: Load the `gpui-kit-design-guides` skill before changing screens, components, spacing, color tokens, or interface copy.
- **Packaging & release**: Read `packaging/README.md` before editing Inno scripts, release scripts, sandbox contracts, or live smoke. Preserve `InitializeSetup` shutdown negotiation, `PrepareToInstall` recheck, and app/setup mutexes.

## Architecture & State Invariants

- **Four-crate unidirectional workspace**: `wsldesktop-core` ← `wsldesktop-adapters` / `wsldesktop-ui` ← `wsldesktop-app`, enforced by `scripts/check_workspace_deps.py`.
  - Keep `wsldesktop-core` platform-independent (`ubuntu-latest` green), `wsldesktop-adapters` as the sole `windows`/`unsafe` boundary, `wsldesktop-ui` as the single i18n source (`crates/wsldesktop-ui/locales/*.yml`, `en` & `zh-CN`), and `wsldesktop-app` organized vertically under `src/features/<feature>/` (exporting `lib.rs` for L3 headless UI tests).
  - Keep `tokio` absent workspace-wide and `gpui-kit` with `default-features = false` (excludes `gpui-pre`).
  - Keep the 8 MiB stack settings (`/STACK:8388608` and `RUST_MIN_STACK = "8388608"` in `.cargo/config.toml`) intact; deep `gpui-kit` view trees overflow Windows MSVC's 1 MiB debug main stack and 2 MiB test worker stack.
- **Blocking I/O & subprocesses**: Run blocking I/O, streaming subprocesses (`wslc events`, `wslc logs -f`, transfers), and sync HTTPS checks on dedicated OS threads bridged via bounded `async_channel` into GPUI `cx.spawn`, keeping blocking pipes off GPUI's `background_executor`. Spawn subprocesses with `CREATE_NO_WINDOW`, `WSL_UTF8=1` (UTF-16LE fallback), `NO_COLOR=1`, separated `stdout`/`stderr`, and `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` for cancellable or long-lived children.
- **State ownership & single exits**:
  - Hold shared services, ports, locks, keepalive handles, and tray channels in `AppServices` (`Global`).
  - Keep **exactly five** decoupled App-level Store `Entity`s surviving hide-to-tray (`QuitMode::Explicit`) window recreation: `AppSettingsStore`, `NavigationStore`, `WslStore`, `WslcStore`, `TaskCenterStore`. Route cross-store reactions unidirectionally through `AppCoordinator` via `cx.emit` (prevents GPUI re-entrant borrow panics); keep `TableState`/`InputState`/drafts/view streams window-local.
  - Route every runtime `zh-CN` ↔ `en` switch exclusively through `AppCoordinator::apply_locale`.

## Engineering Red Lines

1. **Non-elevated runtime (`asInvoker`)**: Keep the GUI process non-elevated so it connects to the user's WSLC session and preserves VHDX ownership. Only the single-argument `--shutdown-running` client may run elevated (SID/session-protected IPC only, no GPUI or gateways). Route only the three typed allowlisted actions through `--elevated-helper` over fixed `%LOCALAPPDATA%\WSLDesktop\elevated-ipc\` (unchanged in **Portable Mode**, verified non-reparse-point; logs return over IPC).
2. **Zero-wakeup & hibernation-friendly**: Keep cold start, list/Overview/Settings browsing, diagnostics export, and tray residency strictly zero-wakeup for stopped **WSL Distro**s and hibernated **WSLC Session**s. Discover WSL from read-only sources (`wsl --list --verbose`, `Lxss` registry, pure-Rust `[MS-VHDX]` headers, `GetCompressedFileSizeW`), and release `wslc events` / `logs -f` on window hide, leaving WSLC (`10s`), or unfocused idle (`60s`).
3. **Lossless, crash-safe writes & lock/cancellation discipline**: Persist JSON atomically with `schema_version` and `.corrupt.<ts>` fallback. Patch `.wslconfig`, `/etc/wsl.conf`, and `settings.yaml` losslessly with SHA-256 optimistic concurrency and 5 rotating backups; write `/etc/wsl.conf` as UTF-8 no-BOM LF via `wsl -u root` pipe and re-terminate if originally stopped. Acquire multi-lock sets atomically via `ResourceLockManager` (fail fast with `DomainError::ResourceLocked`), and honor `NonInterruptible` tasks (**Distro Migration**, Import, **Disk Compaction**, UAC, Clone `--import` phase) blocking quit and `--shutdown-running`.
4. **Source-level redaction**: Redact credentials to `<REDACTED>` and `stdin` payloads to byte counts at `CommandRunner` / `DiagnosticContext` construction; anonymize `<USER>`/`<HOST>`/`<SID>` by default on copy/export.
5. **Five-tier test pyramid**: Match change scope across L1 (unit + `proptest` + i18n key/placeholder checks), L1.5 (virtualization-free Win32 contracts), L2 (headless `TestAppContext`), L3 (headless `TestWindowExt` mounting production `MainWindowView` at `960×620` & `1280×800` across `zh-CN`/`en` with `bounds()` overlap/clipping assertions), and L4 (installer/portable sandbox + opt-in live smoke).
