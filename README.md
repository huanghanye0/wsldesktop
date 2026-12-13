# WSLDesktop

English | [简体中文](README.zh-CN.md)

**WSLDesktop** is a native Windows 10/11 desktop client for managing **WSL Distro** instances and Microsoft **WSLC** (`wslc >= 3.0.1`) workloads, built with Rust and `gpui-kit`.

## Overview

- **WSL Distro Management**: Discover, start, stop, terminate, install (online or local archive/VHDX import), export, clone, migrate across drives, compact VHDX disks, and open integrated or external terminals.
- **Microsoft WSLC Management**: Manage WSLC sessions, containers (create/run, inspect, live stats, logs, interactive shell), images (search, pull, push, save, load, remove), volumes (including VHD volumes), networks, and registry credentials.
- **Zero-Wakeup & Hibernation-Friendly**: Browsing Overview, lists, Settings, diagnostics export, and tray residency never wake stopped WSL distros or hibernated WSLC sessions; real-time event and log streams automatically release when idle or hidden.
- **Lossless Configuration Editing**: Edit `.wslconfig`, `/etc/wsl.conf`, and `settings.yaml` safely with optimistic concurrency checks, comment/encoding preservation, and rotating backups.
- **Native Desktop Experience**: Lightweight non-elevated (`asInvoker`) Windows GUI with system tray integration, task center & diagnostic logs, light/dark themes, and English / Simplified Chinese (`zh-CN`) localization.

## Installation

Choose one of three supported distribution methods from [GitHub Releases](https://github.com/huanghanye0/wsldesktop/releases):

### 1. WinGet

```powershell
winget install --id HuangHanye.WSLDesktop --exact
```

Per-user installation is the default (`/CURRENTUSER`). Pass `--scope machine` to install machine-wide (`/ALLUSERS`).

You can also install directly from the manifest archive attached to a release (`WSLDesktop-<version>-winget-manifests.zip`):

```powershell
Expand-Archive .\WSLDesktop-<version>-winget-manifests.zip -DestinationPath .\winget-manifests
winget install --manifest .\winget-manifests
```

### 2. Installer (`WSLDesktop-<version>-x64-setup.exe`)

Download and run the Inno Setup installer from the [Releases](https://github.com/huanghanye0/wsldesktop/releases) page:

- Defaults to a non-elevated per-user installation under `%LOCALAPPDATA%\Programs\WSLDesktop`.
- Pass `/ALLUSERS` to install machine-wide under `Program Files` (prompts for UAC).
- Pass `/LANG=english` or `/LANG=chinesesimplified` to select the installer language.

### 3. Portable / No-Install (`WSLDesktop-<version>-x64-portable.zip`)

Download and extract `WSLDesktop-<version>-x64-portable.zip` to any writable folder and launch `wsldesktop.exe`:

- Contains `wsldesktop.exe`, `LICENSE`, and `portable.flag`.
- Stores settings, task history, and logs in `./data` beside the executable instead of `%LOCALAPPDATA%\WSLDesktop`.

## License

MIT — see [LICENSE](LICENSE).
