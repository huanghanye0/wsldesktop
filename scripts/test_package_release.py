import hashlib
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
        self.assertIn("CloseApplications=no", source)
        self.assertIn("RestartApplications=no", source)
        self.assertIn("function InitializeSetup: Boolean;", source)
        initialize = source.split("function InitializeSetup: Boolean;", 1)[1].split("function PrepareToInstall", 1)[0]
        self.assertIn("ExtractTemporaryFile('wsldesktop.exe');", initialize)
        self.assertIn("ErrorText := ShutdownError(ExpandConstant('{tmp}\\wsldesktop.exe'), True);", initialize)
        self.assertIn("Result := ErrorText = '';", initialize)
        self.assertIn("Result := ShutdownError(ExpandConstant('{tmp}\\wsldesktop.exe'), True);", source)
        self.assertIn("ErrorText := ShutdownError(ExpandConstant('{app}\\wsldesktop.exe'), False);", source)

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
            self.assertEqual(len(entries), 3)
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

    def test_winget_manifests_use_the_installer_hash_and_both_install_scopes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            installer = root / "WSLDesktop-1.0.0-x64-setup.exe"
            installer.write_bytes(b"abc")
            output = root / "winget"
            package_release.build_winget("1.0.0", installer, output)
            files = sorted(path.name for path in output.iterdir())
            self.assertEqual(files, ["HuangHanye.WSLDesktop.installer.yaml", "HuangHanye.WSLDesktop.locale.en-US.yaml", "HuangHanye.WSLDesktop.yaml"])
            source = (output / files[0]).read_text(encoding="utf-8")
            self.assertIn("InstallerType: inno", source)
            self.assertIn("Scope: user", source)
            self.assertIn("Scope: machine", source)
            self.assertIn("/CURRENTUSER", source)
            self.assertIn("/ALLUSERS", source)
            self.assertIn("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", source.lower())
            self.assertIn("https://github.com/huanghanye0/wsldesktop/releases/download/v1.0.0/WSLDesktop-1.0.0-x64-setup.exe", source)
            self.assertNotIn("@VERSION@", source)
            expected_headers = {
                "HuangHanye.WSLDesktop.installer.yaml": "# yaml-language-server: $schema=https://aka.ms/winget-manifest.installer.1.12.0.schema.json",
                "HuangHanye.WSLDesktop.locale.en-US.yaml": "# yaml-language-server: $schema=https://aka.ms/winget-manifest.defaultLocale.1.12.0.schema.json",
                "HuangHanye.WSLDesktop.yaml": "# yaml-language-server: $schema=https://aka.ms/winget-manifest.version.1.12.0.schema.json",
            }
            for filename, header in expected_headers.items():
                first_line = (output / filename).read_text(encoding="utf-8").splitlines()[0]
                self.assertEqual(first_line, header)

    def test_release_notes_cover_all_three_distribution_methods_and_verification(self):
        unsigned = package_release.render_release_notes("0.1.0", signed=False)
        self.assertIn("WSLDesktop-0.1.0-x64-setup.exe", unsigned)
        self.assertIn("WSLDesktop-0.1.0-x64-portable.zip", unsigned)
        self.assertIn("WSLDesktop-0.1.0-winget-manifests.zip", unsigned)
        self.assertIn("winget install --id HuangHanye.WSLDesktop --exact", unsigned)
        self.assertIn("SmartScreen", unsigned)
        self.assertIn("SHA256SUMS.txt", unsigned)
        self.assertIn("gh attestation verify", unsigned)

        signed = package_release.render_release_notes("0.1.0", signed=True)
        self.assertIn("Authenticode-signed", signed)
        self.assertNotIn("currently **unsigned**", signed)

        with self.assertRaises(ValueError):
            package_release.render_release_notes("../0.1.0")

    def test_release_workflows_wire_github_release_and_winget_submission(self):
        release_workflow = (
            package_release.REPOSITORY / ".github" / "workflows" / "release.yml"
        ).read_text(encoding="utf-8")
        self.assertIn("publish-release:", release_workflow)
        self.assertIn("publish-winget:", release_workflow)
        self.assertIn("gh release create", release_workflow)
        self.assertIn("scripts/submit_winget.ps1", release_workflow)
        self.assertIn("actions/download-artifact@", release_workflow)

        winget_workflow = (
            package_release.REPOSITORY / ".github" / "workflows" / "winget.yml"
        ).read_text(encoding="utf-8")
        self.assertIn("workflow_dispatch:", winget_workflow)
        self.assertIn("scripts/check_winget.py", winget_workflow)
        self.assertIn("scripts/submit_winget.ps1", winget_workflow)


if __name__ == "__main__":
    unittest.main()
