import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import MagicMock, patch

import check_workspace_deps
from check_workspace_deps import check_metadata, check_repository


def make_metadata(nodes_by_name):
    packages = []
    nodes = []
    workspace_members = []
    for name, deps in nodes_by_name.items():
        pkg_id = f"pkg#{name}"
        packages.append({"id": pkg_id, "name": name})
        if name.startswith("wsldesktop-"):
            workspace_members.append(pkg_id)
        nodes.append(
            {
                "id": pkg_id,
                "deps": [{"pkg": f"pkg#{dep}", "name": dep} for dep in deps],
            }
        )
    return {
        "packages": packages,
        "workspace_members": workspace_members,
        "resolve": {"nodes": nodes},
    }


def valid_workspace_graph():
    return {
        "wsldesktop-core": [],
        "wsldesktop-adapters": ["wsldesktop-core", "windows"],
        "wsldesktop-ui": ["wsldesktop-core", "gpui-kit", "rust-i18n"],
        "wsldesktop-app": [
            "wsldesktop-core",
            "wsldesktop-adapters",
            "wsldesktop-ui",
            "gpui-kit",
        ],
        "gpui-kit": ["gpui-fast", "gpui-pre-util"],
        "gpui-fast": [],
        "gpui-pre-util": [],
        "windows": [],
        "rust-i18n": [],
    }


class CheckWorkspaceDepsTest(unittest.TestCase):
    def test_allows_test_only_transitive_windows_sys_for_proptest(self):
        graph = valid_workspace_graph()
        graph["wsldesktop-core"] = ["proptest"]
        graph["proptest"] = ["tempfile"]
        graph["tempfile"] = ["windows-sys"]
        graph["windows-sys"] = []
        metadata = make_metadata(graph)
        core = next(p for p in metadata["packages"] if p["name"] == "wsldesktop-core")
        core["dependencies"] = [{"name": "proptest", "kind": "dev", "optional": False}]
        self.assertEqual(check_metadata(metadata), [])

    def test_rejects_runtime_transitive_windows_sys(self):
        graph = valid_workspace_graph()
        graph["wsldesktop-core"] = ["tempfile"]
        graph["tempfile"] = ["windows-sys"]
        graph["windows-sys"] = []
        metadata = make_metadata(graph)
        core = next(p for p in metadata["packages"] if p["name"] == "wsldesktop-core")
        core["dependencies"] = [{"name": "tempfile", "kind": None, "optional": False}]
        self.assertTrue(
            any(
                "wsldesktop-core" in v and "windows-sys" in v
                for v in check_metadata(metadata)
            )
        )

    def test_rejects_other_test_helper_transitive_windows_sys(self):
        graph = valid_workspace_graph()
        graph["wsldesktop-core"] = ["host-win32-test-helper"]
        graph["host-win32-test-helper"] = ["windows-sys"]
        graph["windows-sys"] = []
        metadata = make_metadata(graph)
        core = next(p for p in metadata["packages"] if p["name"] == "wsldesktop-core")
        core["dependencies"] = [
            {"name": "host-win32-test-helper", "kind": "dev", "optional": False}
        ]
        self.assertTrue(
            any(
                "wsldesktop-core" in v and "windows-sys" in v
                for v in check_metadata(metadata)
            )
        )

    def test_rejects_proptest_runtime_win32_dependencies(self):
        graph = valid_workspace_graph()
        graph["wsldesktop-core"] = ["proptest"]
        graph["proptest"] = ["tempfile"]
        graph["tempfile"] = ["windows-sys"]
        graph["windows-sys"] = []
        metadata = make_metadata(graph)
        core = next(p for p in metadata["packages"] if p["name"] == "wsldesktop-core")
        core["dependencies"] = [{"name": "proptest", "kind": None, "optional": False}]
        self.assertTrue(
            any(
                "wsldesktop-core" in v and "windows-sys" in v
                for v in check_metadata(metadata)
            )
        )

    def test_rejects_direct_test_windows_sys(self):
        graph = valid_workspace_graph()
        graph["wsldesktop-core"] = ["windows-sys"]
        graph["windows-sys"] = []
        metadata = make_metadata(graph)
        core = next(p for p in metadata["packages"] if p["name"] == "wsldesktop-core")
        core["dependencies"] = [
            {"name": "windows-sys", "kind": "dev", "optional": False}
        ]
        self.assertTrue(
            any(
                "wsldesktop-core" in v and "windows-sys" in v
                for v in check_metadata(metadata)
            )
        )

    def test_valid_workspace_graph_passes(self):
        violations = check_metadata(make_metadata(valid_workspace_graph()))
        self.assertEqual(violations, [])

    def test_rejects_transitive_tokio(self):
        graph = valid_workspace_graph()
        graph["wsldesktop-adapters"].append("helper-crate")
        graph["helper-crate"] = ["tokio"]
        graph["tokio"] = []

        violations = check_metadata(make_metadata(graph))
        self.assertTrue(
            any("tokio" in v for v in violations),
            f"expected tokio violation, got: {violations}",
        )

    def test_rejects_gpui_pre_backend(self):
        graph = valid_workspace_graph()
        graph["gpui-kit"].append("gpui-pre")
        graph["gpui-pre"] = []

        violations = check_metadata(make_metadata(graph))
        self.assertTrue(
            any("gpui-pre" in v for v in violations),
            f"expected gpui-pre violation, got: {violations}",
        )

    def test_rejects_core_depending_on_ui_win32_or_i18n(self):
        for forbidden in ("gpui-kit", "windows", "rust-i18n"):
            with self.subTest(forbidden=forbidden):
                graph = valid_workspace_graph()
                graph["wsldesktop-core"].append(forbidden)
                violations = check_metadata(make_metadata(graph))
                self.assertTrue(
                    any("wsldesktop-core" in v and forbidden in v for v in violations),
                    f"expected wsldesktop-core -> {forbidden} violation, got: {violations}",
                )

    def test_rejects_adapters_depending_on_ui_or_i18n(self):
        for forbidden in ("gpui-kit", "rust-i18n"):
            with self.subTest(forbidden=forbidden):
                graph = valid_workspace_graph()
                graph["wsldesktop-adapters"].append(forbidden)
                violations = check_metadata(make_metadata(graph))
                self.assertTrue(
                    any(
                        "wsldesktop-adapters" in v and forbidden in v
                        for v in violations
                    ),
                    f"expected wsldesktop-adapters -> {forbidden} violation, got: {violations}",
                )

    def test_rejects_reverse_and_lateral_workspace_edges(self):
        illegal_edges = [
            ("wsldesktop-core", "wsldesktop-adapters"),
            ("wsldesktop-core", "wsldesktop-ui"),
            ("wsldesktop-core", "wsldesktop-app"),
            ("wsldesktop-adapters", "wsldesktop-ui"),
            ("wsldesktop-adapters", "wsldesktop-app"),
            ("wsldesktop-ui", "wsldesktop-adapters"),
            ("wsldesktop-ui", "wsldesktop-app"),
        ]
        for src, dst in illegal_edges:
            with self.subTest(edge=f"{src}->{dst}"):
                graph = valid_workspace_graph()
                graph[src].append(dst)
                violations = check_metadata(make_metadata(graph))
                self.assertTrue(
                    any(src in v and dst in v for v in violations),
                    f"expected {src} -> {dst} violation, got: {violations}",
                )

    def test_ignores_unactivated_optional_dep_and_rejects_activated_gpui_pre(self):
        metadata = make_metadata(valid_workspace_graph())
        metadata["packages"].append({"id": "pkg#gpui-pre", "name": "gpui-pre"})
        metadata["resolve"]["nodes"].append(
            {"id": "pkg#gpui-pre", "deps": [], "features": []}
        )
        for pkg in metadata["packages"]:
            if pkg["name"] == "gpui-kit":
                pkg["features"] = {
                    "gpui-fast": ["dep:gpui-fast"],
                    "gpui-pre": ["dep:gpui"],
                }
                pkg["dependencies"] = [
                    {
                        "name": "gpui-fast",
                        "rename": None,
                        "optional": True,
                        "kind": None,
                    },
                    {
                        "name": "gpui-pre",
                        "rename": "gpui",
                        "optional": True,
                        "kind": None,
                    },
                ]
        for node in metadata["resolve"]["nodes"]:
            if node["id"] == "pkg#gpui-kit":
                node["features"] = ["gpui-fast"]
                node["deps"].append({"pkg": "pkg#gpui-pre", "name": "gpui"})

        self.assertEqual(check_metadata(metadata), [])

        for node in metadata["resolve"]["nodes"]:
            if node["id"] == "pkg#gpui-kit":
                node["features"] = ["gpui-fast", "gpui-pre"]

        violations = check_metadata(metadata)
        self.assertTrue(
            any("gpui-pre" in v for v in violations),
            f"expected activated gpui-pre violation, got: {violations}",
        )

    def test_rejects_direct_win32_or_i18n_in_ui_and_app(self):
        for member, dep in (
            ("wsldesktop-ui", "windows"),
            ("wsldesktop-ui", "windows-sys"),
            ("wsldesktop-ui", "windows-core"),
            ("wsldesktop-app", "windows"),
            ("wsldesktop-app", "windows-sys"),
            ("wsldesktop-app", "windows-core"),
            ("wsldesktop-app", "rust-i18n"),
        ):
            with self.subTest(member=member, dep=dep):
                graph = valid_workspace_graph()
                graph.setdefault(dep, [])
                graph[member].append(dep)
                violations = check_metadata(make_metadata(graph))
                self.assertTrue(
                    any(member in v and dep in v for v in violations),
                    f"expected {member} -> {dep} direct violation, got: {violations}",
                )

    def test_allows_transitive_win32_in_ui_and_app(self):
        graph = valid_workspace_graph()
        graph["gpui-fast"].append("windows")
        self.assertEqual(check_metadata(make_metadata(graph)), [])

    def test_main_reads_cargo_metadata_as_utf8(self):
        fake_proc = MagicMock(stdout=json.dumps(make_metadata(valid_workspace_graph())))
        with patch(
            "check_workspace_deps.subprocess.run", return_value=fake_proc
        ) as run:
            self.assertEqual(check_workspace_deps.main(), 0)
        self.assertEqual(run.call_args.kwargs.get("encoding"), "utf-8")


def _seed_valid_repo(root: Path):
    (root / ".cargo").mkdir(parents=True)
    (root / ".cargo" / "config.toml").write_text(
        "[target.x86_64-pc-windows-msvc]\n"
        'rustflags = ["-C", "link-arg=/STACK:8388608"]\n'
        "[target.aarch64-pc-windows-msvc]\n"
        'rustflags = ["-C", "link-arg=/STACK:8388608"]\n'
        "[env]\n"
        'RUST_MIN_STACK = "8388608"\n',
        encoding="utf-8",
    )
    manifest = root / "crates" / "wsldesktop-app" / "app.manifest"
    manifest.parent.mkdir(parents=True)
    manifest.write_text(
        '<assembly xmlns="urn:schemas-microsoft-com:asm.v1">'
        '<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security>'
        '<requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/>'
        "</requestedPrivileges></security></trustInfo></assembly>",
        encoding="utf-8",
    )
    for rel in check_workspace_deps.FORBID_UNSAFE_ROOTS:
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("#![forbid(unsafe_code)]\n", encoding="utf-8")
    (root / "crates" / "wsldesktop-app" / "src" / "coordinator.rs").write_text(
        "pub struct AppStores {\n"
        "    settings: Entity<AppSettingsStore>,\n"
        "    navigation: Entity<NavigationStore>,\n"
        "    wsl: Entity<WslStore>,\n"
        "    wslc: Entity<WslcStore>,\n"
        "    tasks: Entity<TaskCenterStore>,\n"
        "}\n"
        "impl AppCoordinator {\n"
        "    pub fn apply_locale(&mut self) {\n"
        '        gpui_kit::component::set_locale("en");\n'
        "    }\n"
        "}\n",
        encoding="utf-8",
    )


class RepositoryInvariantsTest(unittest.TestCase):
    def test_valid_repository_snapshot_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _seed_valid_repo(root)
            self.assertEqual(check_repository(root), [])

    def test_rejects_missing_stack_settings(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _seed_valid_repo(root)
            (root / ".cargo" / "config.toml").write_text(
                "[target.x86_64-pc-windows-msvc]\nrustflags = []\n",
                encoding="utf-8",
            )
            violations = check_repository(root)
            self.assertTrue(any("x86_64-pc-windows-msvc" in v for v in violations))
            self.assertTrue(any("aarch64-pc-windows-msvc" in v for v in violations))
            self.assertTrue(any("RUST_MIN_STACK" in v for v in violations))

    def test_rejects_elevated_app_manifest(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _seed_valid_repo(root)
            (root / "crates" / "wsldesktop-app" / "app.manifest").write_text(
                '<assembly><requestedExecutionLevel level="requireAdministrator" uiAccess="false"/></assembly>',
                encoding="utf-8",
            )
            violations = check_repository(root)
            self.assertTrue(any("asInvoker" in v for v in violations))

    def test_rejects_missing_forbid_unsafe_code(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _seed_valid_repo(root)
            (root / "crates" / "wsldesktop-ui" / "src" / "lib.rs").write_text(
                "// #![forbid(unsafe_code)]\npub mod theme;\n",
                encoding="utf-8",
            )
            violations = check_repository(root)
            self.assertTrue(
                any(
                    "wsldesktop-ui/src/lib.rs" in v and "forbid(unsafe_code)" in v
                    for v in violations
                )
            )

    def test_rejects_direct_set_locale_outside_apply_locale(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _seed_valid_repo(root)
            (root / "crates" / "wsldesktop-app" / "src" / "shell.rs").write_text(
                'fn switch() { gpui_kit::component::set_locale("zh-CN"); }\n',
                encoding="utf-8",
            )
            violations = check_repository(root)
            self.assertTrue(
                any("AppCoordinator::apply_locale" in v for v in violations)
            )

    def test_rejects_blocking_io_in_background_executor_spawn_and_unbounded_channels(
        self,
    ):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _seed_valid_repo(root)
            (root / "crates" / "wsldesktop-app" / "src" / "bad.rs").write_text(
                "fn f() {\n"
                "    let _ = async_channel::unbounded::<u8>();\n"
                '    cx.background_executor().spawn(async move { std::fs::read("x") });\n'
                '    let _ = std::process::Command::new("wsl");\n'
                "}\n",
                encoding="utf-8",
            )
            violations = check_repository(root)
            self.assertTrue(any("unbounded" in v for v in violations))
            self.assertTrue(any("background_executor().spawn" in v for v in violations))
            self.assertTrue(any("std::process::Command" in v for v in violations))

    def test_rejects_extra_global_extra_store_and_coupled_store_fields(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _seed_valid_repo(root)
            (root / "crates" / "wsldesktop-app" / "src" / "extra.rs").write_text(
                "struct RogueGlobal;\n"
                "impl Global for RogueGlobal {}\n"
                "pub struct WslStore { table: TableState, other: Entity<WslcStore> }\n",
                encoding="utf-8",
            )
            (root / "crates" / "wsldesktop-app" / "src" / "coordinator.rs").write_text(
                "pub struct AppStores {\n"
                "    settings: Entity<AppSettingsStore>,\n"
                "    navigation: Entity<NavigationStore>,\n"
                "    wsl: Entity<WslStore>,\n"
                "    wslc: Entity<WslcStore>,\n"
                "    tasks: Entity<TaskCenterStore>,\n"
                "    extra: Entity<ExtraStore>,\n"
                "}\n",
                encoding="utf-8",
            )
            violations = check_repository(root)
            self.assertTrue(any("RogueGlobal" in v for v in violations))
            self.assertTrue(any("TableState" in v for v in violations))
            self.assertTrue(any("Entity<" in v for v in violations))
            self.assertTrue(any("AppStores" in v for v in violations))


if __name__ == "__main__":
    unittest.main()
