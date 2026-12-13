import collections
import json
import subprocess
import sys

GLOBAL_FORBIDDEN = ("tokio", "gpui-pre")

FORBIDDEN_FEATURES = {
    "gpui-kit": ("gpui-pre",),
    "gpui-base": ("gpui-pre",),
    "gpui-component": ("gpui-pre",),
    "gpui-kit-assets": ("gpui-pre",),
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

ALLOWED_WORKSPACE_DEPS = {
    "wsldesktop-core": set(),
    "wsldesktop-adapters": {"wsldesktop-core"},
    "wsldesktop-ui": {"wsldesktop-core"},
    "wsldesktop-app": {"wsldesktop-core", "wsldesktop-adapters", "wsldesktop-ui"},
}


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
        matches = deps_by_key.get(dep_name) or deps_by_key.get(dep_name.replace("_", "-"))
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
    nodes_by_id = {node["id"]: node for node in metadata.get("resolve", {}).get("nodes", [])}
    for node in nodes_by_id.values():
        node_id = node["id"]
        pkg = packages_by_id.get(node_id)
        node_features[node_id] = set(node.get("features", []))
        adjacency[node_id] = _active_dep_ids(
            node, pkg, node_id in workspace_member_ids
        )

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
                production_deps = set(_active_dep_ids(
                    nodes_by_id[member_id], packages_by_id.get(member_id), False
                ))
                checked_adjacency = dict(adjacency)
                checked_adjacency[member_id] = [
                    dep for dep in adjacency.get(member_id, ())
                    if dep in production_deps or id_to_name.get(dep) != "proptest"
                ]
                checked_reachable = _reachable_packages(member_id, checked_adjacency, id_to_name)
                checked_reachable |= {id_to_name[dep] for dep in adjacency.get(member_id, ())}
            if forbidden in checked_reachable:
                violations.append(
                    f"{member_name}: forbidden dependency '{forbidden}' is reachable"
                )

        if member_name in ALLOWED_WORKSPACE_DEPS:
            allowed_ws = ALLOWED_WORKSPACE_DEPS[member_name]
            for ws_dep in sorted(reachable & workspace_member_names):
                if ws_dep != member_name and ws_dep not in allowed_ws:
                    violations.append(
                        f"{member_name}: illegal workspace dependency on '{ws_dep}'"
                    )

    return violations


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

    violations = check_metadata(metadata)
    if violations:
        for item in violations:
            print(f"ERROR: {item}", file=sys.stderr)
        return 1
    print("Workspace dependency guard passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
