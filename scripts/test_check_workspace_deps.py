import json
import unittest
from unittest.mock import MagicMock, patch

import check_workspace_deps
from check_workspace_deps import check_metadata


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
        self.assertTrue(any("wsldesktop-core" in v and "windows-sys" in v for v in check_metadata(metadata)))

    def test_rejects_other_test_helper_transitive_windows_sys(self):
        graph = valid_workspace_graph()
        graph["wsldesktop-core"] = ["host-win32-test-helper"]
        graph["host-win32-test-helper"] = ["windows-sys"]
        graph["windows-sys"] = []
        metadata = make_metadata(graph)
        core = next(p for p in metadata["packages"] if p["name"] == "wsldesktop-core")
        core["dependencies"] = [{"name": "host-win32-test-helper", "kind": "dev", "optional": False}]
        self.assertTrue(any("wsldesktop-core" in v and "windows-sys" in v for v in check_metadata(metadata)))

    def test_rejects_proptest_runtime_win32_dependencies(self):
        graph = valid_workspace_graph()
        graph["wsldesktop-core"] = ["proptest"]
        graph["proptest"] = ["tempfile"]
        graph["tempfile"] = ["windows-sys"]
        graph["windows-sys"] = []
        metadata = make_metadata(graph)
        core = next(p for p in metadata["packages"] if p["name"] == "wsldesktop-core")
        core["dependencies"] = [{"name": "proptest", "kind": None, "optional": False}]
        self.assertTrue(any("wsldesktop-core" in v and "windows-sys" in v for v in check_metadata(metadata)))

    def test_rejects_direct_test_windows_sys(self):
        graph = valid_workspace_graph()
        graph["wsldesktop-core"] = ["windows-sys"]
        graph["windows-sys"] = []
        metadata = make_metadata(graph)
        core = next(p for p in metadata["packages"] if p["name"] == "wsldesktop-core")
        core["dependencies"] = [{"name": "windows-sys", "kind": "dev", "optional": False}]
        self.assertTrue(any("wsldesktop-core" in v and "windows-sys" in v for v in check_metadata(metadata)))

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
                    any(
                        "wsldesktop-core" in v and forbidden in v
                        for v in violations
                    ),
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
        metadata["resolve"]["nodes"].append({"id": "pkg#gpui-pre", "deps": [], "features": []})
        for pkg in metadata["packages"]:
            if pkg["name"] == "gpui-kit":
                pkg["features"] = {
                    "gpui-fast": ["dep:gpui-fast"],
                    "gpui-pre": ["dep:gpui"],
                }
                pkg["dependencies"] = [
                    {"name": "gpui-fast", "rename": None, "optional": True, "kind": None},
                    {"name": "gpui-pre", "rename": "gpui", "optional": True, "kind": None},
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

    def test_main_reads_cargo_metadata_as_utf8(self):
        fake_proc = MagicMock(stdout=json.dumps(make_metadata(valid_workspace_graph())))
        with patch("check_workspace_deps.subprocess.run", return_value=fake_proc) as run:
            self.assertEqual(check_workspace_deps.main(), 0)
        self.assertEqual(run.call_args.kwargs.get("encoding"), "utf-8")


if __name__ == "__main__":
    unittest.main()
