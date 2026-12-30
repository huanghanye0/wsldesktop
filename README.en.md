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

## License

[MIT](LICENSE)
