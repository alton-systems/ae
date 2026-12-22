#!/usr/bin/env python3
"""Checks the licence each part of the repository declares.

- crates/ashilla is MPL-2.0 (ADR 0025, amendment of 2026-12-22): every
  file in it but LICENSE starts with an `SPDX-License-Identifier:
  MPL-2.0` line, and its Cargo.toml and its fuzz crate's say
  `license = "MPL-2.0"`.
- Everything else is GPL-3.0-or-later (ADR 0012): every other
  Cargo.toml declares it (itself, or through the workspace's), and an
  SPDX header anywhere else, where a file has one, says it.

Files are those git knows of, and new ones it doesn't ignore yet.
"""

import pathlib
import re
import subprocess
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
ASHILLA = "crates/ashilla/"
MPL = "MPL-2.0"
GPL = "GPL-3.0-or-later"
HEADER = re.compile(r"^\W*SPDX-License-Identifier:\s*(\S+)")


def files() -> list[str]:
    listed = subprocess.run(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout.split("\n")
    return sorted({f for f in listed if f and (ROOT / f).is_file()})


def header(path: pathlib.Path) -> str | None:
    """The licence the file's SPDX line names, in its first 3 lines."""
    try:
        with path.open(encoding="utf-8") as f:
            for _ in range(3):
                match = HEADER.match(f.readline())
                if match:
                    return match.group(1)
    except UnicodeDecodeError:
        return None
    return None


def declared(manifest: str, workspace: str | None) -> str | None:
    package = tomllib.loads((ROOT / manifest).read_text()).get("package", {})
    license = package.get("license")
    if isinstance(license, dict) and license.get("workspace"):
        return workspace
    return license


def main() -> int:
    problems = []
    root = tomllib.loads((ROOT / "Cargo.toml").read_text())
    workspace = root.get("workspace", {}).get("package", {}).get("license")
    if workspace != GPL:
        problems.append(f"Cargo.toml: the workspace's license is {workspace!r}, not {GPL}")

    for name in files():
        path = ROOT / name
        if name.startswith(ASHILLA):
            if name == ASHILLA + "LICENSE":
                continue
            if header(path) != MPL:
                problems.append(f"{name}: no `SPDX-License-Identifier: {MPL}` line at the top")
        else:
            found = header(path)
            if found is not None and found != GPL:
                problems.append(f"{name}: SPDX header says {found}, not {GPL}")
        if name.endswith("Cargo.toml") and name != "Cargo.toml":
            want = MPL if name.startswith(ASHILLA) else GPL
            got = declared(name, workspace)
            if got != want:
                problems.append(f"{name}: license is {got!r}, not {want}")

    if not (ROOT / ASHILLA / "LICENSE").is_file():
        problems.append(f"{ASHILLA}LICENSE: missing (the text of {MPL})")

    if problems:
        print("Licences (crates/ashilla is MPL-2.0, the rest GPL-3.0-or-later):")
        for problem in problems:
            print(f"  {problem}")
        return 1
    print(f"licences ok: {ASHILLA} is {MPL}, everything else {GPL}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
