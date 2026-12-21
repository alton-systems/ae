#!/usr/bin/env python3
"""Fails if any build of ae could be made with panic = "abort".

ae catches panics at its boundaries: mlua turns a value passed to the
wrong VM into a panic, and ADR 0025 has ae catch it rather than die
(docs/spikes/luau.md). That only works if panics unwind. This checks
every place Cargo takes the panic strategy from, in this repository:

- [profile.*] in every Cargo.toml (Cargo only reads the root one, but a
  member's would take effect if it became the root);
- [profile.*] and rustflags in .cargo/config.toml or .cargo/config;
- CARGO_PROFILE_<NAME>_PANIC and RUSTFLAGS in the GitHub workflows.

Usage: check-panic-unwind.py [repository root]. Exits 1 and lists
every offending setting, or prints what it checked and exits 0.
"""

import pathlib
import re
import sys
import tomllib

ABORT_FLAG = re.compile(r"-C\s*panic\s*=\s*abort|panic=abort")
ENV_PANIC = re.compile(r"CARGO_PROFILE_\w+_PANIC\s*[:=]\s*['\"]?abort", re.IGNORECASE)


def profiles(doc, where, problems):
    for name, profile in doc.get("profile", {}).items():
        if profile.get("panic") == "abort":
            problems.append(f'{where}: [profile.{name}] panic = "abort"')


def rustflags(doc, where, problems):
    sections = [("build", doc.get("build", {}))]
    sections += [(f"target.{t}", v) for t, v in doc.get("target", {}).items()]
    for name, section in sections:
        for key in ("rustflags", "rustdocflags"):
            flags = section.get(key, [])
            text = " ".join(flags) if isinstance(flags, list) else str(flags)
            if ABORT_FLAG.search(text):
                problems.append(f"{where}: [{name}] {key} sets panic=abort")


def main():
    root = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve()
    problems, checked = [], []

    for manifest in sorted(root.glob("**/Cargo.toml")):
        if "target" in manifest.relative_to(root).parts:
            continue
        rel = manifest.relative_to(root)
        profiles(tomllib.loads(manifest.read_text()), rel, problems)
        checked.append(str(rel))

    for name in (".cargo/config.toml", ".cargo/config"):
        config = root / name
        if config.exists():
            doc = tomllib.loads(config.read_text())
            profiles(doc, name, problems)
            rustflags(doc, name, problems)
            checked.append(name)

    for workflow in sorted((root / ".github/workflows").glob("*.y*ml")):
        rel = workflow.relative_to(root)
        for number, line in enumerate(workflow.read_text().splitlines(), 1):
            if ENV_PANIC.search(line) or (
                "RUSTFLAGS" in line and ABORT_FLAG.search(line)
            ):
                problems.append(f"{rel}:{number}: {line.strip()}")
        checked.append(str(rel))

    if problems:
        print('panic = "abort" would stop ae from catching panics:')
        for problem in problems:
            print(f"  {problem}")
        return 1
    print(f"panic strategy is unwind everywhere ({len(checked)} files checked)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
