#!/usr/bin/env python3
"""Fails if the ashilla crate depends on ae.

Ashilla never depends on the editor that embeds it (ADR 0025, amendment
of 2026-12-22): buffers, history and permissions come in through its
host. This walks every dependency of `ashilla` that Cargo resolves,
normal, dev and build alike, however indirect, and the direct
dependencies of its fuzz crate (outside the workspace), and fails on
any package named `ae` or `ae-*`.
"""

import json
import pathlib
import subprocess
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
FUZZ = ROOT / "crates" / "ashilla" / "fuzz" / "Cargo.toml"


def is_ae(name: str) -> bool:
    return name == "ae" or name.startswith("ae-") or name.startswith("ae_")


def main() -> int:
    metadata = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1"],
            cwd=ROOT,
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    names = {package["id"]: package["name"] for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    start = [id for id, name in names.items() if name == "ashilla"]
    if not start:
        print("no ashilla package in the workspace")
        return 1

    problems = []
    seen = set()
    stack = [(start[0], ["ashilla"])]
    while stack:
        id, path = stack.pop()
        if id in seen:
            continue
        seen.add(id)
        for dep in nodes[id]["deps"]:
            name = names[dep["pkg"]]
            if is_ae(name):
                problems.append(" -> ".join(path + [name]))
            stack.append((dep["pkg"], path + [name]))

    fuzz = tomllib.loads(FUZZ.read_text())
    for table in ("dependencies", "dev-dependencies", "build-dependencies"):
        for name, spec in fuzz.get(table, {}).items():
            package = spec.get("package", name) if isinstance(spec, dict) else name
            if is_ae(package):
                problems.append(f"ashilla-fuzz -> {package} ({table})")

    if problems:
        print("crates/ashilla must not depend on ae (ADR 0025):")
        for problem in sorted(problems):
            print(f"  {problem}")
        return 1
    print(f"ashilla depends on nothing of ae ({len(seen) - 1} dependencies checked)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
