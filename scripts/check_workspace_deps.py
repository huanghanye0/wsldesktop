import collections
import json
import re
import subprocess
import sys
import tomllib
import xml.etree.ElementTree as ET
from pathlib import Path

REPOSITORY = Path(__file__).resolve().parent.parent

GLOBAL_FORBIDDEN = ("tokio", "gpui-pre", "gpui-fast")

FORBIDDEN_FEATURES = {
    "gpui-kit": ("gpui-fast",),
    "gpui-base": ("gpui-fast",),
    "gpui-component": ("gpui-fast",),
    "gpui-kit-assets": ("gpui-fast",),
}

MEMBER_FORBIDDEN = {
    "wsldesktop-core": (
        "gpui-kit",
        "windows",
        "windows-sys",
        "windows-core",
        "rust-i18n",
    ),
    "wsldesktop-adapters": (
        "gpui-kit",
        "rust-i18n",
    ),
}

MEMBER_DIRECT_FORBIDDEN = {
    "wsldesktop-ui": (
        "windows",
        "windows-sys",
        "windows-core",
    ),
    "wsldesktop-app": (
        "windows",
        "windows-sys",
        "windows-core",
        "rust-i18n",
    ),
}

ALLOWED_WORKSPACE_DEPS = {
    "wsldesktop-core": set(),
    "wsldesktop-adapters": {"wsldesktop-core"},
    "wsldesktop-ui": {"wsldesktop-core"},
    "wsldesktop-app": {"wsldesktop-core", "wsldesktop-adapters", "wsldesktop-ui"},
}

FORBID_UNSAFE_ROOTS = (
    "crates/wsldesktop-core/src/lib.rs",
    "crates/wsldesktop-ui/src/lib.rs",
    "crates/wsldesktop-app/src/lib.rs",
    "crates/wsldesktop-app/src/main.rs",
)

STACK_TARGETS = (
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
)

REQUIRED_STACK_BYTES = "8388608"

ALLOWED_APP_GLOBALS = frozenset({"AppServices", "AppRuntime", "DesktopOwner"})

EXPECTED_APP_STORES = frozenset(
    {
        "AppSettingsStore",
        "NavigationStore",
        "WslStore",
        "WslcStore",
        "TaskCenterStore",
    }
)

FORBIDDEN_STORE_FIELD_TOKENS = (
    "Entity<",
    "AppStores",
    "AppCoordinator",
    "TableState",
    "InputState",
)

FORBIDDEN_BG_SPAWN_TOKENS = (
    "std::fs::",
    "std::process::",
    "std::net::",
    "ureq::",
    "recv_blocking(",
    "send_blocking(",
    "CommandRunner",
    "WslGateway",
    "WslcGateway",
    "HostIntegration",
    "HostTelemetryPort",
    "UpdateCheckerPort",
    "JsonStore",
)

_COMMENT_OR_STRING_RE = re.compile(
    r'//[^\n]*|/\*[\s\S]*?\*/|r(#*)"[\s\S]*?"\1|"(?:\\.|[^"\\])*"'
)
_SET_LOCALE_RE = re.compile(r"\bset_locale\s*\(")
_BG_SPAWN_RE = re.compile(r"background_executor\s*\(\s*\)\s*\.\s*spawn\s*\(")
_UNBOUNDED_CHANNEL_RE = re.compile(r"\basync_channel::unbounded\b")
_STD_COMMAND_RE = re.compile(r"\b(?:std::)?process::Command\b")
_IMPL_GLOBAL_RE = re.compile(
    r"\bimpl\s+(?:gpui_kit::)?Global\s+for\s+([A-Za-z0-9_]+)\b"
)
_STORE_STRUCT_RE = re.compile(r"\bstruct\s+([A-Za-z0-9_]*Store)\s*\{")
_APP_STORES_STRUCT_RE = re.compile(r"\bstruct\s+AppStores\s*\{")
_ENTITY_TYPE_RE = re.compile(r"\bEntity\s*<\s*([A-Za-z0-9_]+)\s*>")
_APPLY_LOCALE_FN_RE = re.compile(r"\bfn\s+apply_locale\s*\(")


def _activated_optional_dep_keys(pkg, enabled_features):
    features_map = pkg.get("features") or {}
    activated = set()
    seen = set()
    queue = collections.deque(enabled_features)
    while queue:
        feat = queue.popleft()
        if feat in seen:
            continue
        seen.add(feat)
        activated.add(feat)
        for item in features_map.get(feat, ()):
            if item.startswith("dep:"):
                activated.add(item[4:])
            elif "/" in item:
                prefix = item.split("/", 1)[0]
                if not prefix.endswith("?"):
                    activated.add(prefix)
            elif item in features_map and item not in seen:
                queue.append(item)
    return activated


def _active_dep_ids(node, pkg, is_workspace_member):
    raw_deps = node.get("deps", [])
    manifest_deps = pkg.get("dependencies") if pkg else None
    if not manifest_deps:
        return [dep["pkg"] for dep in raw_deps]

    enabled_features = set(node.get("features", []))
    activated_opt_keys = _activated_optional_dep_keys(pkg, enabled_features)

    deps_by_key = collections.defaultdict(list)
    excluded_dev_keys = set()
    for mdep in manifest_deps:
        kind = mdep.get("kind")
        dep_key = mdep.get("rename") or mdep.get("name")
        if kind == "dev" and not is_workspace_member:
            excluded_dev_keys.update((dep_key, dep_key.replace("-", "_")))
            continue
        deps_by_key[dep_key].append(mdep)
        deps_by_key[dep_key.replace("-", "_")].append(mdep)

    active = []
    for dep in raw_deps:
        dep_name = dep.get("name", "")
        matches = deps_by_key.get(dep_name) or deps_by_key.get(
            dep_name.replace("_", "-")
        )
        if not matches:
            if dep_name in excluded_dev_keys:
                continue
            active.append(dep["pkg"])
            continue
        has_required = any(not m.get("optional", False) for m in matches)
        if has_required:
            active.append(dep["pkg"])
            continue
        candidate_keys = {m.get("rename") or m.get("name") for m in matches}
        if candidate_keys & activated_opt_keys:
            active.append(dep["pkg"])
    return active


def _reachable_packages(start_id, adjacency, id_to_name):
    visited = set()
    queue = collections.deque(adjacency.get(start_id, ()))
    reachable = set()
    while queue:
        dep_id = queue.popleft()
        if dep_id in visited:
            continue
        visited.add(dep_id)
        name = id_to_name.get(dep_id)
        if name is not None:
            reachable.add(name)
        for nxt in adjacency.get(dep_id, ()):
            if nxt not in visited:
                queue.append(nxt)
    return reachable


def check_metadata(metadata):
    packages_by_id = {pkg["id"]: pkg for pkg in metadata.get("packages", [])}
    id_to_name = {pkg_id: pkg["name"] for pkg_id, pkg in packages_by_id.items()}
    workspace_member_ids = set(metadata.get("workspace_members", []))
    workspace_member_names = {
        id_to_name[mid] for mid in workspace_member_ids if mid in id_to_name
    }

    adjacency = {}
    node_features = {}
    nodes_by_id = {
        node["id"]: node for node in metadata.get("resolve", {}).get("nodes", [])
    }
    for node in nodes_by_id.values():
        node_id = node["id"]
        pkg = packages_by_id.get(node_id)
        node_features[node_id] = set(node.get("features", []))
        adjacency[node_id] = _active_dep_ids(node, pkg, node_id in workspace_member_ids)

    violations = []
    for node_id, features in sorted(node_features.items()):
        pkg_name = id_to_name.get(node_id, node_id)
        for forbidden_feat in FORBIDDEN_FEATURES.get(pkg_name, ()):
            if forbidden_feat in features:
                violations.append(
                    f"{pkg_name}: forbidden feature '{forbidden_feat}' is enabled"
                )

    for member_id in sorted(workspace_member_ids):
        member_name = id_to_name.get(member_id, member_id)
        reachable = _reachable_packages(member_id, adjacency, id_to_name)

        for forbidden in (*GLOBAL_FORBIDDEN, *MEMBER_FORBIDDEN.get(member_name, ())):
            checked_reachable = reachable
            if member_name == "wsldesktop-core" and forbidden == "windows-sys":
                production_deps = set(
                    _active_dep_ids(
                        nodes_by_id[member_id], packages_by_id.get(member_id), False
                    )
                )
                checked_adjacency = dict(adjacency)
                checked_adjacency[member_id] = [
                    dep
                    for dep in adjacency.get(member_id, ())
                    if dep in production_deps or id_to_name.get(dep) != "proptest"
                ]
                checked_reachable = _reachable_packages(
                    member_id, checked_adjacency, id_to_name
                )
                checked_reachable |= {
                    id_to_name[dep] for dep in adjacency.get(member_id, ())
                }
            if forbidden in checked_reachable:
                violations.append(
                    f"{member_name}: forbidden dependency '{forbidden}' is reachable"
                )

        direct = {
            id_to_name[dep] for dep in adjacency.get(member_id, ()) if dep in id_to_name
        }
        for forbidden in MEMBER_DIRECT_FORBIDDEN.get(member_name, ()):
            if forbidden in direct:
                if forbidden == "rust-i18n":
                    reason = "keep wsldesktop-ui as the single i18n source"
                else:
                    reason = "keep wsldesktop-adapters as the sole Win32 boundary"
                violations.append(
                    f"{member_name}: forbidden direct dependency '{forbidden}' ({reason})"
                )

        if member_name in ALLOWED_WORKSPACE_DEPS:
            allowed_ws = ALLOWED_WORKSPACE_DEPS[member_name]
            for ws_dep in sorted(reachable & workspace_member_names):
                if ws_dep != member_name and ws_dep not in allowed_ws:
                    violations.append(
                        f"{member_name}: illegal workspace dependency on '{ws_dep}'"
                    )

    return violations


def _strip_rust_comments(source):
    def replace(match):
        token = match.group(0)
        if token.startswith(("//", "/*")):
            return "\n" * token.count("\n")
        return token

    return _COMMENT_OR_STRING_RE.sub(replace, source)


def _extract_brace_block(text, open_brace_index):
    depth = 0
    for idx in range(open_brace_index, len(text)):
        ch = text[idx]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return text[open_brace_index + 1 : idx]
    return ""


def check_cargo_stack_config(repo_root):
    violations = []
    config_path = Path(repo_root) / ".cargo" / "config.toml"
    reason = (
        "deep gpui-kit view trees overflow Windows MSVC's 1 MiB debug main stack "
        "and 2 MiB test worker stack"
    )
    if not config_path.is_file():
        return [f".cargo/config.toml: missing ({reason})"]
    data = tomllib.loads(config_path.read_text(encoding="utf-8"))
    targets = data.get("target") or {}
    expected_arg = f"link-arg=/STACK:{REQUIRED_STACK_BYTES}"
    for target in STACK_TARGETS:
        flags = (targets.get(target) or {}).get("rustflags") or []
        if expected_arg not in flags:
            violations.append(
                f".cargo/config.toml: target.{target}.rustflags must include "
                f"'{expected_arg}' ({reason})"
            )
    env_table = data.get("env") or {}
    min_stack = env_table.get("RUST_MIN_STACK")
    if isinstance(min_stack, dict):
        min_stack = min_stack.get("value")
    if str(min_stack) != REQUIRED_STACK_BYTES:
        violations.append(
            f".cargo/config.toml: env.RUST_MIN_STACK must be '{REQUIRED_STACK_BYTES}' "
            f"({reason})"
        )
    return violations


def check_app_manifest(repo_root):
    manifest_path = Path(repo_root) / "crates" / "wsldesktop-app" / "app.manifest"
    if not manifest_path.is_file():
        return ["crates/wsldesktop-app/app.manifest: missing asInvoker manifest"]
    root = ET.fromstring(manifest_path.read_text(encoding="utf-8"))
    levels = [
        item for item in root.iter() if item.tag.endswith("requestedExecutionLevel")
    ]
    if (
        len(levels) != 1
        or levels[0].get("level") != "asInvoker"
        or levels[0].get("uiAccess") != "false"
    ):
        return [
            "crates/wsldesktop-app/app.manifest: must preserve "
            "requestedExecutionLevel level='asInvoker' uiAccess='false' so GUI stays non-elevated",
        ]
    return []


def check_source_invariants(repo_root):
    root = Path(repo_root)
    violations = []

    for rel in FORBID_UNSAFE_ROOTS:
        path = root / rel
        if not path.is_file():
            violations.append(f"{rel}: missing crate root")
            continue
        code = _strip_rust_comments(path.read_text(encoding="utf-8"))
        if "#![forbid(unsafe_code)]" not in code:
            violations.append(
                f"{rel}: missing #![forbid(unsafe_code)] "
                "(keep wsldesktop-adapters as the sole unsafe boundary)"
            )

    crates_dir = root / "crates"
    if not crates_dir.is_dir():
        return violations

    for crate_dir in sorted(crates_dir.iterdir()):
        src_dir = crate_dir / "src"
        if not src_dir.is_dir():
            continue
        crate_name = crate_dir.name
        for rs_file in sorted(src_dir.rglob("*.rs")):
            rel = rs_file.relative_to(root).as_posix()
            code = _strip_rust_comments(rs_file.read_text(encoding="utf-8"))

            for match in _BG_SPAWN_RE.finditer(code):
                brace_idx = code.find("{", match.end())
                body = _extract_brace_block(code, brace_idx) if brace_idx != -1 else ""
                for token in FORBIDDEN_BG_SPAWN_TOKENS:
                    if token in body:
                        violations.append(
                            f"{rel}: blocking token '{token}' inside background_executor().spawn; "
                            "run blocking I/O on dedicated OS threads via crate::io with bounded async_channel"
                        )
            if _UNBOUNDED_CHANNEL_RE.search(code):
                violations.append(
                    f"{rel}: async_channel::unbounded is forbidden; use async_channel::bounded"
                )
            if crate_name != "wsldesktop-adapters" and _STD_COMMAND_RE.search(code):
                violations.append(
                    f"{rel}: std::process::Command is forbidden outside wsldesktop-adapters; "
                    "route subprocesses through wsldesktop_adapters::command::CommandRunner"
                )

            for match in _SET_LOCALE_RE.finditer(code):
                allowed = False
                if rel == "crates/wsldesktop-app/src/coordinator.rs":
                    fn_match = _APPLY_LOCALE_FN_RE.search(code)
                    if fn_match:
                        brace_idx = code.find("{", fn_match.end())
                        if brace_idx != -1:
                            body = _extract_brace_block(code, brace_idx)
                            body_start = brace_idx + 1
                            body_end = body_start + len(body)
                            allowed = body_start <= match.start() < body_end
                if not allowed:
                    violations.append(
                        f"{rel}: direct set_locale() call is forbidden; "
                        "route runtime locale switches exclusively through AppCoordinator::apply_locale"
                    )

            if crate_name == "wsldesktop-app":
                for match in _IMPL_GLOBAL_RE.finditer(code):
                    global_name = match.group(1)
                    if global_name not in ALLOWED_APP_GLOBALS:
                        violations.append(
                            f"{rel}: unexpected GPUI Global '{global_name}'; "
                            "hold shared services, ports, locks, keepalive handles, and tray channels in AppServices"
                        )
                for match in _STORE_STRUCT_RE.finditer(code):
                    store_name = match.group(1)
                    body = _extract_brace_block(code, match.end() - 1)
                    for forbidden_tok in FORBIDDEN_STORE_FIELD_TOKENS:
                        if forbidden_tok in body:
                            violations.append(
                                f"{rel}: {store_name} contains forbidden '{forbidden_tok}'; "
                                "route cross-store reactions through AppCoordinator via cx.emit "
                                "and keep TableState/InputState window-local"
                            )

    coordinator_path = root / "crates" / "wsldesktop-app" / "src" / "coordinator.rs"
    if coordinator_path.is_file():
        code = _strip_rust_comments(coordinator_path.read_text(encoding="utf-8"))
        stores_match = _APP_STORES_STRUCT_RE.search(code)
        if not stores_match:
            violations.append(
                "crates/wsldesktop-app/src/coordinator.rs: missing AppStores definition"
            )
        else:
            body = _extract_brace_block(code, stores_match.end() - 1)
            found_stores = _ENTITY_TYPE_RE.findall(body)
            if (
                len(found_stores) != len(EXPECTED_APP_STORES)
                or set(found_stores) != EXPECTED_APP_STORES
            ):
                violations.append(
                    "crates/wsldesktop-app/src/coordinator.rs: AppStores must hold exactly the five "
                    f"decoupled App-level stores {sorted(EXPECTED_APP_STORES)}, found {found_stores}"
                )

    return violations


def check_repository(repo_root=REPOSITORY):
    return [
        *check_cargo_stack_config(repo_root),
        *check_app_manifest(repo_root),
        *check_source_invariants(repo_root),
    ]


def main():
    proc = subprocess.run(
        [
            "cargo",
            "metadata",
            "--format-version",
            "1",
            "--filter-platform",
            "x86_64-pc-windows-msvc",
        ],
        check=True,
        capture_output=True,
        encoding="utf-8",
        text=True,
    )
    metadata = json.loads(proc.stdout)

    violations = [*check_metadata(metadata), *check_repository(REPOSITORY)]
    if violations:
        for item in violations:
            print(f"ERROR: {item}", file=sys.stderr)
        return 1
    print("Workspace dependency and architecture guard passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
