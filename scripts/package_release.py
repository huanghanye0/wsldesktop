import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

REPOSITORY = Path(__file__).resolve().parent.parent


def validate_version(version):
    if not re.fullmatch(
        r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z]+(?:[.-][0-9A-Za-z]+)*)?", version
    ):
        raise ValueError(
            "expected a numeric release version with an optional pre-release suffix"
        )
    if any(
        len(part) > 1 and part.startswith("0")
        for part in version.split("-", 1)[0].split(".")
    ):
        raise ValueError("release version components cannot have leading zeroes")
    return version


def build_portable(executable, license_path, output):
    entries = {
        "LICENSE": Path(license_path).read_bytes(),
        "portable.flag": b"",
        "wsldesktop.exe": Path(executable).read_bytes(),
    }
    _write_zip(output, entries)


def _write_zip(output, entries):
    with ZipFile(output, "w", compression=ZIP_DEFLATED, compresslevel=9) as archive:
        for name, payload in sorted(entries.items()):
            entry = ZipInfo(name, date_time=(2020, 1, 1, 0, 0, 0))
            entry.compress_type = ZIP_DEFLATED
            entry.external_attr = 0o100644 << 16
            archive.writestr(entry, payload, compresslevel=9)


def workspace_version():
    with (REPOSITORY / "Cargo.toml").open("rb") as source:
        return validate_version(tomllib.load(source)["workspace"]["package"]["version"])


def build_artifacts(version, executable, installer, output):
    from check_pe import validate

    validate_version(version)
    executable, installer, output = map(Path, (executable, installer, output))
    validate(executable, version, True)
    if installer.name != f"WSLDesktop-{version}-x64-setup.exe":
        raise ValueError("installer filename differs from the release version")
    output.mkdir(parents=True, exist_ok=True)
    published_installer = output / installer.name
    if installer.resolve() != published_installer.resolve():
        shutil.copyfile(installer, published_installer)
    portable = output / f"WSLDesktop-{version}-x64-portable.zip"
    build_portable(executable, REPOSITORY / "LICENSE", portable)
    artifacts = sorted([published_installer, portable])
    checksums = "".join(
        f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n"
        for path in artifacts
    )
    (output / "SHA256SUMS.txt").write_text(checksums, encoding="utf-8", newline="\n")
    return artifacts


def extract_tag_changes(tag, repo_root=REPOSITORY):
    def run_git(*args):
        return subprocess.run(
            ["git", *args],
            cwd=repo_root,
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
        )

    tag_body = run_git("tag", "-l", "--format=%(contents:body)", tag)
    if tag_body.returncode == 0:
        body = tag_body.stdout.split("-----BEGIN PGP SIGNATURE-----", 1)[0].strip()
        if body:
            return body

    previous = run_git("describe", "--tags", "--abbrev=0", "--match", "v*", f"{tag}^")
    if previous.returncode == 0 and previous.stdout.strip():
        rev_range = f"{previous.stdout.strip()}..{tag}"
        log_args = ("log", "--no-merges", "--pretty=format:%s", rev_range)
    else:
        log_args = ("log", "--no-merges", "-n", "10", "--pretty=format:%s", tag)
    commits = run_git(*log_args)
    if commits.returncode != 0:
        return ""
    lines = [
        f"- {line.strip()}"
        for line in commits.stdout.splitlines()
        if line.strip() and not line.strip().lower().startswith("bump workspace version")
    ]
    return "\n".join(lines)


def render_release_notes(version, signed=False, changes=None):
    validate_version(version)
    installer_name = f"WSLDesktop-{version}-x64-setup.exe"
    portable_name = f"WSLDesktop-{version}-x64-portable.zip"
    tag = f"v{version}"
    signing_note = (
        "Release executables are Authenticode-signed."
        if signed
        else (
            "Release binaries are currently **unsigned**. Windows SmartScreen may "
            'display an "Unknown publisher" warning on first launch. Verify the '
            "`SHA256SUMS.txt` digest and GitHub Artifact Attestation below before running."
        )
    )
    changes_text = (changes or "").strip()
    if changes_text:
        summary_block = f"### What's Changed\n\n{changes_text}\n\n"
    else:
        summary_block = (
            "Native Windows 10/11 desktop client for WSL Distro instances and Microsoft WSLC resources.\n\n"
        )
    return (
        f"## WSLDesktop {tag}\n"
        "\n"
        f"{summary_block}"
        "### Installation\n"
        "\n"
        "Choose one of two supported distribution methods:\n"
        "\n"
        "1. **Installer (Recommended)** — Download and run "
        f"`{installer_name}`.\n"
        "   - Defaults to a non-elevated per-user install under `%LOCALAPPDATA%\\Programs\\WSLDesktop`.\n"
        "   - Pass `/ALLUSERS` for a machine-wide install under `Program Files`, and `/LANG=english` or `/LANG=chinesesimplified` to select the wizard language.\n"
        "2. **Portable (No-Install)** — Download and extract "
        f"`{portable_name}`, then launch `wsldesktop.exe`.\n"
        "   - Contains `wsldesktop.exe`, `LICENSE`, and `portable.flag`; stores app settings and logs in `./data` beside the executable.\n"
        "\n"
        "### Security & Verification\n"
        "\n"
        f"- {signing_note}\n"
        "- Verify file checksums against `SHA256SUMS.txt`:\n"
        "  ```powershell\n"
        f"  Get-FileHash .\\{installer_name}, .\\{portable_name} -Algorithm SHA256\n"
        "  ```\n"
        "- Verify GitHub Actions build provenance using the GitHub CLI:\n"
        "  ```powershell\n"
        f"  gh attestation verify .\\{installer_name} --owner huanghanye0\n"
        f"  gh attestation verify .\\{portable_name} --owner huanghanye0\n"
        "  ```\n"
    )


def main():
    parser = argparse.ArgumentParser(
        description="Build deterministic Portable and installer release artifacts"
    )
    parser.add_argument("--version")
    parser.add_argument("--print-version", action="store_true")
    parser.add_argument("--release-notes", type=Path)
    parser.add_argument("--signed", action="store_true")
    parser.add_argument("--changes")
    parser.add_argument("--changes-file", type=Path)
    parser.add_argument("--from-tag")
    parser.add_argument(
        "--executable",
        type=Path,
        default=REPOSITORY / "target/x86_64-pc-windows-msvc/release/wsldesktop.exe",
    )
    parser.add_argument("--installer", type=Path)
    parser.add_argument("--output", type=Path, default=REPOSITORY / "dist")
    options = parser.parse_args()
    try:
        version = (
            validate_version(options.version)
            if options.version
            else workspace_version()
        )
        if options.print_version:
            print(version)
            return 0
        if options.release_notes is not None:
            changes = options.changes
            if options.changes_file is not None:
                changes = options.changes_file.read_text(encoding="utf-8")
            elif changes is None and options.from_tag:
                changes = extract_tag_changes(options.from_tag)
            options.release_notes.parent.mkdir(parents=True, exist_ok=True)
            options.release_notes.write_text(
                render_release_notes(version, signed=options.signed, changes=changes),
                encoding="utf-8",
                newline="\n",
            )
            return 0
        if options.installer is None:
            parser.error("--installer is required when building release artifacts")
        artifacts = build_artifacts(
            version, options.executable, options.installer, options.output
        )
        print(
            json.dumps(
                {"version": version, "artifacts": [path.name for path in artifacts]},
                indent=2,
            )
        )
        return 0
    except (OSError, ValueError) as error:
        print(f"Release packaging failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
