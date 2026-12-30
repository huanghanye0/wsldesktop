# WSLDesktop

A desktop manager for WSL and WSLC on Windows, built with Native Shell (NSH): a TSX UI plus a Rust native module.

[简体中文](README.md) | English

[Download latest](https://github.com/huanghanye0/wsldesktop/releases/latest) · [Issues](https://github.com/huanghanye0/wsldesktop/issues)

## Features

| Area | Capabilities |
|---|---|
| Distros | Status and disk usage, start/stop/restart/terminate, set default, install (online catalog / local import), unregister, migrate, VHDX compaction and export |
| WSLC | Sessions, containers, images, volumes, networks and registry credentials; pull images, run containers, clean up resources |
| Terminal | Embedded multi-tab ConPTY terminal (default distro / named distro / WSLC session and container), maximize and drag-resize, external terminal templates |
| Configuration | Lossless editing of `.wslconfig`, `/etc/wsl.conf` and WSLC `settings.yaml`: rotating backups, conflict detection, elevation approval, atomic writes |
| Tasks | Resource-lock conflict checks, cancellation, 50-entry history, 2000 log lines per task, redacted command log with details |
| System | Win32-only telemetry sampling (never wakes WSL/WSLC), diagnostics export, theme / language / fonts, signed auto-update |

- UI: `nsh-ui` components and semantic tokens from `theme.json`; light / dark / follow system; English / Simplified Chinese.
- Security: `nsh.json` declares no `capabilities`; path, symlink, size, redaction and elevation approvals are all enforced in Rust.

## Download

Windows x64 only. Grab the latest build from [Releases](https://github.com/huanghanye0/wsldesktop/releases/latest):

| File | Purpose |
|---|---|
| `WSLDesktop-setup.exe` | Installer |
| `WSLDesktop.zip` | Portable package |
| `WSLDesktop-<version>-windows-x86_64.zip` | Auto-update archive (used with `latest.json`) |

Requirements: Windows 10/11 x64; WSL 2 (managing distros requires WSL installed); WSLC 3.0.5.0 optional (container features).

## Development

Toolchain: `nsh` CLI 0.11.1, Rust ≥ 1.85 (edition 2024); no `package.json` and no Bun/Node build step.

```bash
nsh run                    # Run locally (hot-reload TSX, rebuild Rust on change)
nsh check                  # Type check (tsc + cargo check)
nsh build                  # Validate assets, locales and theme bundles
nsh test -j 1              # TSX headless E2E against the real Rust backend, serial
cargo test --manifest-path ext/wsldesktop-native/Cargo.toml
nsh package --target windows
```

## Architecture

Unidirectional data flow: Rust `AppState` is the single source of truth; TSX only keeps a mirror.

```text
TSX: App.tsx → src/app/AppShell → src/pages/* → src/store/appStore.ts (Backend singleton)
                                               ↑ on_* subscriptions / UiEvent stream
Rust: ext/wsldesktop-native (nshm)
      api/ DTOs · runtime/ (state/events/tasks/settings) · config/ lossless config
      platform/ Win32 · wsl/ distros · wslc/ containers · terminal.rs ConPTY
```

| Path | Responsibility |
|---|---|
| `src/app/` | Shell, navigation, command palette, title bar, sidebar, status bar |
| `src/pages/` | Pages and dialogs (Overview / Distros / Wslc / Tasks / Settings / ConfigEditor / TerminalDock…) |
| `src/ui/`, `src/lib/` | Shared components and UI-free utilities |
| `ext/wsldesktop-native/` | Rust native module (nshm crate) |
| `locales/`, `theme.json` | 9 locale namespaces (en / zh-CN), semantic theme tokens |
| `.github/workflows/` | CI, CodeQL, automatic release |

## Release

Pushing to `main` triggers CI. Once it passes, the `Release` workflow reads the version from `nsh.json`: if the matching tag and GitHub Release do not exist yet, it builds all three packages, generates signed `latest.json` / `latest.json.sig`, creates an annotated tag and publishes the GitHub Release. You can also push a `v*` tag manually to release immediately. See `AGENTS.md` for details.

## License

[MIT](LICENSE)
