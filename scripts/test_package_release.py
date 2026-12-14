import hashlib
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

import package_release


class ReleaseArtifacts(unittest.TestCase):
    def test_release_versions_cannot_escape_artifact_paths(self):
        for version in ["../1.0.0", "1.0.0/other", "v1.0.0", "01.0.0", "1.0", "1.0.0\n"]:
            with self.subTest(version=version), self.assertRaises(ValueError):
                package_release.validate_version(version)

    def test_installer_negotiates_shutdown_before_app_mutex_check(self):
        source = (package_release.REPOSITORY / "packaging" / "inno" / "wsldesktop.iss").read_text(encoding="utf-8")
        self.assertIn("AppMutex=Local\\WSLDesktop.SingleInstance.v1", source)
        self.assertIn("SetupMutex=Local\\WSLDesktop.Setup", source)
        self.assertIn("CloseApplications=no", source)
        self.assertIn("RestartApplications=no", source)
        self.assertIn("function InitializeSetup: Boolean;", source)
        initialize = source.split("function InitializeSetup: Boolean;", 1)[1].split("function PrepareToInstall", 1)[0]
        self.assertIn("ExtractTemporaryFile('wsldesktop.exe');", initialize)
        self.assertIn(
            "ErrorText := ShutdownError(ExpandConstant('{tmp}\\wsldesktop.exe'), True);",
            initialize,
            "InitializeSetup must negotiate shutdown before Setup's early AppMutex check",
        )
        self.assertIn("Result := ErrorText = '';", initialize)
        prepare = source.split("function PrepareToInstall", 1)[1].split("function HasPurgeSwitch", 1)[0]
        self.assertIn(
            "Result := ShutdownError(ExpandConstant('{tmp}\\wsldesktop.exe'), True);",
            prepare,
            "PrepareToInstall must recheck shutdown negotiation before replacing files",
        )
        self.assertIn("ErrorText := ShutdownError(ExpandConstant('{app}\\wsldesktop.exe'), False);", source)
        self.assertNotIn("taskkill", source.lower())
        self.assertNotIn("terminateprocess", source.lower())
        self.assertIn("ContainsRegisteredDistro(Root)", source)
        self.assertIn("(GetFileAttributesW(Root) and ReparsePoint) <> 0", source)
        self.assertIn("procedure RemoveOwnedRunEntry;", source)

    def test_installer_supports_opt_in_silent_relaunch_without_breaking_ci_silent_install(self):
        source = (package_release.REPOSITORY / "packaging" / "inno" / "wsldesktop.iss").read_text(encoding="utf-8")
        self.assertIn(
            'Filename: "{app}\\wsldesktop.exe"; Description: "{cm:LaunchProgram,WSLDesktop}"; Flags: nowait postinstall skipifsilent runasoriginaluser',
            source,
        )
        self.assertIn(
            'Filename: "{app}\\wsldesktop.exe"; Flags: nowait runasoriginaluser; Check: ShouldRelaunchAfterSilentUpdate',
            source,
        )
        self.assertIn("function ShouldRelaunchAfterSilentUpdate: Boolean;", source)
        self.assertIn("Result := WizardSilent and HasSwitch('/RELAUNCH');", source)

    def test_checksums_cover_the_exact_published_artifacts(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            executable = root / "wsldesktop.exe"
            executable.write_bytes(b"binary")
            installer = root / "WSLDesktop-1.0.0-x64-setup.exe"
            installer.write_bytes(b"installer")
            output = root / "dist"
            with patch("check_pe.validate") as validate:
                artifacts = package_release.build_artifacts("1.0.0", executable, installer, output)
            validate.assert_called_once_with(executable, "1.0.0", True)
            entries = (output / "SHA256SUMS.txt").read_text().splitlines()
            self.assertEqual(len(entries), 2)
            self.assertEqual({entry.split("  ")[1] for entry in entries}, {path.name for path in artifacts})
            for entry in entries:
                digest, name = entry.split("  ")
                self.assertEqual(digest, hashlib.sha256((output / name).read_bytes()).hexdigest())
            self.assertEqual((output / installer.name).read_bytes(), installer.read_bytes())

    def test_portable_contains_only_the_binary_license_and_mode_marker(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            executable = root / "wsldesktop.exe"
            executable.write_bytes(b"binary")
            license_path = root / "LICENSE"
            license_path.write_text("MIT", encoding="utf-8")
            (root / "data").mkdir()
            (root / "data" / "settings.json").write_text("private")
            output = root / "portable.zip"
            package_release.build_portable(executable, license_path, output)
            with ZipFile(output) as archive:
                self.assertEqual(sorted(archive.namelist()), ["LICENSE", "portable.flag", "wsldesktop.exe"])
                self.assertEqual(archive.read("wsldesktop.exe"), b"binary")
                self.assertEqual(archive.read("LICENSE"), b"MIT")
                self.assertEqual(archive.read("portable.flag"), b"")
            first = output.read_bytes()
            package_release.build_portable(executable, license_path, output)
            self.assertEqual(output.read_bytes(), first)

    def test_release_notes_cover_installer_portable_and_verification(self):
        unsigned = package_release.render_release_notes("0.1.0", signed=False)
        self.assertIn("WSLDesktop-0.1.0-x64-setup.exe", unsigned)
        self.assertIn("WSLDesktop-0.1.0-x64-portable.zip", unsigned)
        self.assertNotIn("winget", unsigned.lower())
        self.assertIn("SmartScreen", unsigned)
        self.assertIn("SHA256SUMS.txt", unsigned)
        self.assertIn("gh attestation verify", unsigned)

        signed = package_release.render_release_notes("0.1.0", signed=True)
        self.assertIn("Authenticode-signed", signed)
        self.assertNotIn("currently **unsigned**", signed)

        with self.assertRaises(ValueError):
            package_release.render_release_notes("../0.1.0")

        with_changes = package_release.render_release_notes(
            "0.1.4",
            changes="- Upgrade gpui-kit to 1.0.\n- Stop tracking Cargo.lock.",
        )
        self.assertIn("### What's Changed", with_changes)
        self.assertIn("- Upgrade gpui-kit to 1.0.", with_changes)
        self.assertIn("- Stop tracking Cargo.lock.", with_changes)

    def test_extract_tag_changes_prefers_annotated_body_and_falls_back_to_commits(self):
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            git = lambda *args: subprocess.run(
                ["git", *args],
                cwd=repo,
                check=True,
                capture_output=True,
                text=True,
            )
            git("init")
            git("config", "user.email", "test@example.com")
            git("config", "user.name", "Test")
            (repo / "a.txt").write_text("v1", encoding="utf-8")
            git("add", "a.txt")
            git("commit", "-m", "Initial commit")
            git("tag", "-a", "v0.1.0", "-m", "WSLDesktop v0.1.0")

            (repo / "a.txt").write_text("v2", encoding="utf-8")
            git("add", "a.txt")
            git("commit", "-m", "Upgrade gpui-kit to 1.0")
            (repo / "b.txt").write_text("bump", encoding="utf-8")
            git("add", "b.txt")
            git("commit", "-m", "Bump workspace version to 0.1.1")
            git(
                "tag",
                "-a",
                "v0.1.1",
                "-m",
                "WSLDesktop v0.1.1\n\n- Upgrade gpui-kit to 1.0 and adapt async window APIs.",
            )
            self.assertEqual(
                package_release.extract_tag_changes("v0.1.1", repo_root=repo),
                "- Upgrade gpui-kit to 1.0 and adapt async window APIs.",
            )

            git("tag", "-a", "v0.1.2", "-m", "WSLDesktop v0.1.2")
            (repo / "c.txt").write_text("v3", encoding="utf-8")
            git("add", "c.txt")
            git("commit", "-m", "Fix page-wheel scrolling")
            (repo / "d.txt").write_text("bump", encoding="utf-8")
            git("add", "d.txt")
            git("commit", "-m", "Bump workspace version to 0.1.3")
            git("tag", "-a", "v0.1.3", "-m", "WSLDesktop v0.1.3")
            self.assertEqual(
                package_release.extract_tag_changes("v0.1.3", repo_root=repo),
                "- Fix page-wheel scrolling",
            )

    def test_release_workflow_publishes_github_release_without_winget(self):
        release_workflow = (
            package_release.REPOSITORY / ".github" / "workflows" / "release.yml"
        ).read_text(encoding="utf-8")
        self.assertIn("publish-release:", release_workflow)
        self.assertIn("gh release create", release_workflow)
        self.assertIn("actions/download-artifact@", release_workflow)
        self.assertIn("fetch-depth: 0", release_workflow)
        self.assertIn('--from-tag "$TAG_NAME"', release_workflow)
        self.assertNotIn("winget", release_workflow.lower())
        self.assertFalse(
            (package_release.REPOSITORY / ".github" / "workflows" / "winget.yml").exists()
        )


if __name__ == "__main__":
    unittest.main()
