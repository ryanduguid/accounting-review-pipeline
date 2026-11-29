# Copyright 2026 Ryan Duguid
# SPDX-License-Identifier: AGPL-3.0-or-later
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.

"""Select workflow jobs or components from a Git diff without losing the source of a rename."""

from __future__ import annotations

import fnmatch
import json
import os
import subprocess


def changed_paths(base: str, head: str) -> list[str]:
    result = subprocess.run(  # nosec B607
        ["git", "diff", "--name-only", "--no-renames", "-z", base, head],
        check=True,
        capture_output=True,
        text=True,
    )
    return [path for path in result.stdout.split("\0") if path]


def matches(paths: list[str], patterns: list[str]) -> bool:
    return any(
        fnmatch.fnmatchcase(path, pattern) for path in paths for pattern in patterns
    )


def parse_components(text: str) -> dict[str, list[str]]:
    """Read `<component dir>: <dependent dir> ...` lines into a dependents map."""
    graph = {}
    for line in text.splitlines():
        if line.strip():
            name, _, dependents = line.partition(":")
            graph[name.strip()] = dependents.split()
    unknown = {name for names in graph.values() for name in names} - graph.keys()
    if unknown:
        raise ValueError(f"CI_COMPONENTS names unknown dependents: {sorted(unknown)}")
    return graph


def select_components(paths: list[str], graph: dict[str, list[str]]) -> list[str]:
    """A path inside a component selects it and its dependents; any other path selects all."""
    selected = set()
    for path in paths:
        owner = next((name for name in graph if path.startswith(name + "/")), None)
        if owner is None:
            return list(graph)
        selected.update((owner, *graph[owner]))
    return [name for name in graph if name in selected] or list(graph)


def known_commit(base: str) -> bool:
    return (
        bool(base)
        and subprocess.run(  # nosec B607
            ["git", "cat-file", "-e", f"{base}^{{commit}}"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        ).returncode
        == 0
    )


def main() -> None:
    base = os.environ.get("CI_BASE", "")
    head = os.environ.get("CI_HEAD", "HEAD")
    components = os.environ.get("CI_COMPONENTS", "")
    if components.strip():
        graph = parse_components(components)
        paths = changed_paths(base, head) if known_commit(base) else []
        print("components=" + json.dumps(select_components(paths, graph)))
        return
    patterns = os.environ["CI_PATHS"].splitlines()
    if not any(patterns):
        raise ValueError("CI_PATHS must include at least one path pattern")
    selected = not known_commit(base) or matches(changed_paths(base, head), patterns)
    print(f"run={str(selected).lower()}")


if __name__ == "__main__":
    main()
