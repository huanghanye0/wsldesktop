# Distribution builds

Run from the repository root in a Windows MSVC development shell with Rust,
Python 3.11+ and Inno Setup 7.1.1 available:

```powershell
python -m pip install -r scripts/requirements-packaging.txt
scripts/build_release.ps1 -InnoCompiler 'C:\path\to\ISCC.exe'
scripts/test_distribution.ps1
```

The build uses `cargo dist-build`, validates the GUI subsystem, 8 MiB stack,
asInvoker manifest, icon, Cargo version and static CRT imports, then produces
the installer, Portable ZIP, winget manifest ZIP and `SHA256SUMS.txt` in `dist/`.
Portable contains only `wsldesktop.exe`, `LICENSE` and `portable.flag`.
Identical ZIP inputs produce identical ZIP bytes; this does not claim that
independent Rust or Inno builds are reproducible.

The installer defaults to a non-elevated per-user installation in
`%LOCALAPPDATA%\Programs\WSLDesktop`; `/ALLUSERS` selects Program Files and UAC.
Use `/LANG=english` or `/LANG=chinesesimplified` to select the wizard language.
The standard app data folder is separate from the installation. Both upgrade
and uninstall negotiate `--shutdown-running` before changing program files.
Noninterruptible tasks, dirty drafts and active operations block the change.
No forced process termination is used. `InitializeSetup` negotiates shutdown
before Setup's early `AppMutex` check, which would otherwise reject even an
idle running instance. `PrepareToInstall` repeats the negotiation before file
replacement. The existing Setup and uninstall mutex checks remain in place;
noninterruptible tasks and dirty drafts prevent Setup from opening.

Uninstall preserves standard app data unless the unchecked interactive choice
or `/PURGEDATA` explicitly requests removal. Purge removes recognized app
settings, history, journals and logs. Unknown files, config backups, workload
disks, reparse directories and registered WSL Distro paths are preserved.
Host configuration files are never removed. A Run value is removed only if its
quoted executable belongs to this installation and a second read still matches.

The sandbox requires no running WSLDesktop instance, no existing installation
registration and no WSLDesktop Run value. It uses a marked direct child of the
system temporary folder and verifies the IPC server PID before shutdown. It
never force-kills a process. `-KeepSandbox` retains successful evidence;
failure also retains the folder and writes `target/packaging-last-sandbox.txt`.
`-TestDataPurge` additionally requires the standard app data folder to be absent;
do not delete existing user data to satisfy this precondition. CI uses this
option in its disposable runner. A restricted medium-integrity token keeps the
test GUI non-elevated when the runner shell is elevated. The sandbox verifies
that the installer closes an idle IPC primary before initial installation and
a real idle application before upgrading. Blocking scenarios require a fresh
receipt from the typed IPC handler, not merely a nonzero installer exit code.

The ignored live smoke tests run only with explicit opt-in:

```powershell
$env:WSLDESKTOP_LIVE_SMOKE = '1'
cargo test -p wsldesktop-adapters --test live_smoke -- --ignored --nocapture --test-threads=1
Remove-Item Env:WSLDESKTOP_LIVE_SMOKE
```

They query versions, WSL discovery, WSLC system information and native process
telemetry. Before the first production WSL discovery, a separate readonly
`wsl --list --verbose` query establishes the distro-state baseline. Both
discoveries must preserve every initially stopped distro, even when a workload
VM process already exists; missing or unknown states also fail the contract.
The fake-based regressions run without opting into live host access. The smoke
tests do not start, stop, migrate or remove workloads. Concurrent user workload
changes can invalidate the before/after zero-wakeup assertion.

`release.yml` validates `main` pushes, `v*` tags and manual dispatches. It pins
the tool/action versions, builds and sandboxes the distributions, validates
winget schema 1.12.0, checks SHA-256, generates GitHub Artifact Attestations and
uploads the files with their provenance bundle. On `v*` tag pushes, the
`publish-release` job re-verifies `SHA256SUMS.txt` and publishes the GitHub
Release (marking `-alpha`/`-beta`/`-rc` tags as prereleases) with the installer,
Portable ZIP, winget manifest archive, `SHA256SUMS.txt` and provenance bundle.
On stable `v*` tags, the `publish-winget` job invokes `scripts/submit_winget.ps1`
using pinned, Authenticode-verified `wingetcreate.exe` (`v1.28.1.0`) to submit a
PR to `microsoft/winget-pkgs` when the `WINGET_TOKEN` repository secret
(`public_repo` scope) is configured; without `WINGET_TOKEN`, submission is
skipped cleanly and can be triggered later via the manual `winget.yml` workflow.
Attestation availability depends on GitHub's repository/plan support; a local
build cannot substitute for a signed GitHub Actions provenance run.

Optional signing uses `WSLDESKTOP_SIGNING_CERTIFICATE_BASE64`,
`WSLDESKTOP_SIGNING_CERTIFICATE_PASSWORD`, `WSLDESKTOP_SIGNTOOL` and
`WSLDESKTOP_TIMESTAMP_URL`. Without a certificate the artifacts are unsigned.
The temporary certificate is removed after signing. Release notes must explain
the expected SmartScreen/unknown-publisher prompt and the checksum/provenance
verification steps. Signing is not a V1 prerequisite.

API references: [Inno Setup help](https://jrsoftware.org/ishelp/),
[winget manifests](https://github.com/microsoft/winget-cli/tree/v1.30.310/schemas/JSON/manifests/v1.12.0),
[GitHub artifact attestations](https://docs.github.com/en/actions/security-for-github-actions/using-artifact-attestations),
[SignTool](https://learn.microsoft.com/en-us/windows/win32/seccrypto/signtool).
