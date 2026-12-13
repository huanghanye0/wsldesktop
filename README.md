# WSLDesktop

Native Windows 10/11 desktop client for **WSL Distro** instances and Microsoft **WSLC** (`wslc >= 3.0.1`), built with Rust (edition 2024) and `gpui-kit`.

## Installation

Every release is distributed in three ways via [GitHub Releases](https://github.com/huanghanye0/wsldesktop/releases):

### 1. WinGet

Install from the Windows Package Manager community repository (available once the manifest PR is merged):

```powershell
winget install --id HuangHanye.WSLDesktop --exact
```

Per-user installation is the default (`/CURRENTUSER`). Pass `--scope machine` to install machine-wide (`/ALLUSERS`).

You can also install directly from the validated manifest archive attached to each release (`WSLDesktop-<version>-winget-manifests.zip`):

```powershell
Expand-Archive .\WSLDesktop-<version>-winget-manifests.zip -DestinationPath .\winget-manifests
winget install --manifest .\winget-manifests
```

### 2. Installer (`WSLDesktop-<version>-x64-setup.exe`)

Download and run the Inno Setup installer from the [Releases](https://github.com/huanghanye0/wsldesktop/releases) page:

- Defaults to a non-elevated per-user installation under `%LOCALAPPDATA%\Programs\WSLDesktop`.
- Pass `/ALLUSERS` to install machine-wide under `Program Files` (prompts for UAC).
- Pass `/LANG=english` or `/LANG=chinesesimplified` to choose the wizard language.
- Upgrades and uninstalls negotiate a safe exit (`--shutdown-running`) rather than force-terminating the process.

### 3. Portable / No-Install (`WSLDesktop-<version>-x64-portable.zip`)

Download and extract `WSLDesktop-<version>-x64-portable.zip` to any writable folder and run `wsldesktop.exe`:

- Contains only `wsldesktop.exe`, `LICENSE`, and `portable.flag`.
- Stores settings, history, and logs in `./data` beside the executable instead of `%LOCALAPPDATA%\WSLDesktop`.

## Verifying Release Artifacts

Each GitHub Release includes `SHA256SUMS.txt` and a GitHub Artifact Attestation bundle:

```powershell
# Verify SHA-256 checksums
Get-FileHash .\WSLDesktop-<version>-x64-setup.exe, .\WSLDesktop-<version>-x64-portable.zip -Algorithm SHA256

# Verify GitHub Actions build provenance
gh attestation verify .\WSLDesktop-<version>-x64-setup.exe --owner huanghanye0
gh attestation verify .\WSLDesktop-<version>-x64-portable.zip --owner huanghanye0
```

> **Note:** Unsigned releases may trigger a Windows SmartScreen "Unknown publisher" prompt. Verify checksums and build provenance before launching.

## Release Workflows (GitHub Actions)

| Workflow | Trigger | Purpose |
| --- | --- | --- |
| `.github/workflows/ci.yml` | Push (`main`, `feat/**`, `fix/**`), PR (`main`), manual | Formatting, workspace dependency guard, packaging tests, Clippy, Windows L1–L3 tests, and Linux `wsldesktop-core` tests |
| `.github/workflows/release.yml` | Push (`main`, tags `v*`), manual | Static CRT release build, PE metadata verification, Inno installer + Portable ZIP + WinGet manifest generation, WinGet schema v1.12.0 validation, installer sandbox tests, Artifact Attestations, GitHub Release publication (on `v*` tags), and optional WinGet PR submission (on stable `v*` tags) |
| `.github/workflows/winget.yml` | Manual (`workflow_dispatch`) | Re-verify and submit an existing published `vX.Y.Z` release's WinGet manifests to `microsoft/winget-pkgs` |

### Optional Repository Secrets

- `WINGET_TOKEN` — GitHub PAT with `public_repo` scope for automated PR submission to `microsoft/winget-pkgs`. Without it, `publish-winget` skips cleanly and you can submit later via the **WinGet submission** workflow.
- `WSLDESKTOP_SIGNING_CERTIFICATE_BASE64`, `WSLDESKTOP_SIGNING_CERTIFICATE_PASSWORD`, and variable `WSLDESKTOP_TIMESTAMP_URL` — optional Authenticode signing for release executables.

### Cutting a Release

1. Update `[workspace.package].version` in `Cargo.toml` and refresh `Cargo.lock`.
2. Commit and push to `main`.
3. Create and push the matching tag (`git tag -a vX.Y.Z -m "Release vX.Y.Z" && git push origin vX.Y.Z`).

See `packaging/README.md` for local distribution build, sandbox contract, and live smoke instructions.

## Development & Verification

```powershell
cargo fmt --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
python scripts/check_workspace_deps.py
python -m unittest discover -s scripts -p 'test_*.py'
```

## License

MIT — see [LICENSE](LICENSE).
