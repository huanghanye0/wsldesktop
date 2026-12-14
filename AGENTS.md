# AGENTS.md

Windows 10/11 (including Windows Home) native desktop client for **WSL Distro** and Microsoft **WSLC** (baseline `3.0.5`).

## Workflow & Verification

1. Create a dedicated task branch before editing project files.
2. Pass every PR CI gate before committing:

   ```powershell
   cargo fmt --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   python scripts/check_workspace_deps.py
   python -m unittest discover -s scripts -p 'test_*.py'
   ```

3. Merge the completed branch into `main`, commit the merge, and push `main` to `origin`.
4. For releases, create an annotated tag (`git tag -a vX.Y.Z`) whose body concisely summarizes what changed or was upgraded in that version (rendered automatically into the GitHub Release notes by `scripts/package_release.py`).
5. Close the corresponding GitHub issue with a completion note linking merged commits, validation results, and remaining limitations.
6. Run live host smoke (`WSLDESKTOP_LIVE_SMOKE=1`) or `scripts/test_distribution.ps1` only from a non-elevated terminal with explicit operator approval (see `packaging/README.md`).

## Context Pointers

- **Code navigation**: When `.codegraph/` exists, use `codegraph_explore` (or `codegraph explore "<query>"`) before grep/find or raw reads.
- **GPUI architecture & testing**: Load the `gpui-kit` skill before architecture, state-ownership, GPUI mechanics, or headless UI test work.
- **UI layout, styling & copy**: Load the `gpui-kit-design-guides` skill before changing screens, components, spacing, color tokens, or interface copy.
- **Packaging & release**: Read `packaging/README.md` before editing Inno scripts, release scripts, sandbox contracts, or live smoke.

## Runtime & Security Red Lines

1. **Blocking I/O & subprocesses**: Run blocking I/O, streaming subprocesses (`wslc events`, `wslc logs -f`, transfers), and sync HTTPS checks on dedicated OS threads bridged via bounded `async_channel` (`crate::io`), never blocking GPUI's `background_executor`. Spawn subprocesses through `CommandRunner` with `CREATE_NO_WINDOW`, `WSL_UTF8=1` (UTF-16LE fallback), `NO_COLOR=1`, separated `stdout`/`stderr`, and `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` for cancellable or long-lived children.
2. **Non-elevated GUI & elevation boundary**: Keep the GUI non-elevated (preserves WSLC session access and VHDX ownership). Only single-argument `--shutdown-running` may run elevated (SID/session-protected IPC only, no GPUI or gateways). Route elevated actions exclusively through typed `ElevatedAction` over `%LOCALAPPDATA%\WSLDesktop\elevated-ipc\` (unchanged in **Portable Mode**, verified non-reparse-point; logs return over IPC).
3. **Zero-wakeup & hibernation**: Keep cold start, Overview/list/Settings browsing, diagnostics export, and tray residency strictly zero-wakeup for stopped **WSL Distro**s and hibernated **WSLC Session**s (read-only `wsl --list --verbose`, `Lxss` registry, `[MS-VHDX]` headers, `GetCompressedFileSizeW`). Release `wslc events` / `logs -f` on window hide, leaving WSLC (`10s`), or unfocused idle (`60s`).
4. **Crash-safe writes, locks & cancellation**: Persist JSON atomically with `schema_version` and `.corrupt.<ts>` fallback. Patch `.wslconfig`, `/etc/wsl.conf`, and `settings.yaml` losslessly with SHA-256 optimistic concurrency and 5 rotating backups; write `/etc/wsl.conf` as UTF-8 no-BOM LF via `wsl -u root` pipe and re-terminate if originally stopped. Acquire multi-lock sets atomically via `ResourceLockManager`, and honor `NonInterruptible` tasks (**Distro Migration**, Import, **Disk Compaction**, UAC, Clone `--import` phase) blocking quit and `--shutdown-running`.
5. **Source-level redaction**: Redact credentials to `<REDACTED>` and `stdin` payloads to byte counts at `CommandRunner` / `DiagnosticContext` construction; anonymize `<USER>`/`<HOST>`/`<SID>` by default on copy/export.
6. **Five-tier test pyramid**: Match change scope across L1 (unit + `proptest` + i18n checks), L1.5 (virtualization-free Win32 contracts), L2 (`TestAppContext`), L3 (`TestWindowExt` mounting `MainWindowView` at `960×620` & `1280×800` across `zh-CN`/`en` with `bounds()` overlap/clipping assertions), and L4 (installer/portable sandbox + opt-in live smoke).
