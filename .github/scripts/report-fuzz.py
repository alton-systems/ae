#!/usr/bin/env python3
"""Opens an issue for each case the fuzzer just wrote (docs/fuzzing.md).

A case is a file in regressions/ that git doesn't know: what broke and
the seed in its first comments, then the shrunk sequence. One that has an
open issue already, by title, gets a comment there instead. With
--dry-run it only prints them.
"""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

REGRESSIONS = "crates/ae/src/app/fuzz/regressions"
# GitHub's limit for an issue is 65,536 characters.
LONGEST = 50_000


def run(*command):
    done = subprocess.run(command, check=True, capture_output=True, text=True)
    return done.stdout


def read(path):
    """The title and the text of the issue for the case in `path`."""
    text = Path(path).read_text(encoding="utf-8")
    lines = text.splitlines()
    first = re.fullmatch(r"# (\S+) \(seed (.+)\)", lines[0])
    if first is None:
        sys.exit(f"{path} doesn't start with an invariant and a seed")
    invariant, seed = first.groups()
    comments = [line for line in lines[1:] if line.startswith("#")]
    how = "\n".join(line.removeprefix("#").strip() for line in comments)
    title = f"Fuzzer: {invariant}"
    # Two panics are the same bug if they are in the same place.
    if invariant == "no-panic":
        title += f" at {how.split(': ')[0]}"

    if len(text) > LONGEST:
        text = text[:LONGEST] + "\n# (cut here: too long for an issue)\n"
    commit = run("git", "rev-parse", "HEAD").strip()
    # Longer than any run of backticks inside, or the text would end it.
    ticks = max((len(run) for run in re.findall("`+", text + how)), default=0)
    fence = "`" * max(3, ticks + 1)
    body = f"""The nightly fuzzing broke an invariant.

- Invariant: `{invariant}`
- Seed: `{seed}`
- Commit: {commit}

{fence}text
{how}
{fence}

The shrunk sequence. Saved as `{REGRESSIONS}/{Path(path).name}`, `cargo test` replays it:

{fence}text
{text.rstrip()}
{fence}

`docs/fuzzing.md` says what to do with it.
"""
    server, repository, job = (
        os.environ.get(name)
        for name in ("GITHUB_SERVER_URL", "GITHUB_REPOSITORY", "GITHUB_RUN_ID")
    )
    if job:
        body += f"\nFound by {server}/{repository}/actions/runs/{job}\n"
    return title, body


def main():
    dry = "--dry-run" in sys.argv
    new = run("git", "ls-files", "--others", "--exclude-standard", "-z", REGRESSIONS)
    cases = [read(path) for path in sorted(filter(None, new.split("\0")))]
    if not cases:
        print("no case was written: the build or the fuzzer itself failed")
        return
    if dry:
        for title, body in cases:
            print(f"=== {title}\n{body}")
        return
    listed = run("gh", "issue", "list", "--state", "open", "--limit", "1000", "--json", "number,title")
    known = {issue["title"]: str(issue["number"]) for issue in json.loads(listed)}
    for title, body in cases:
        if title in known:
            print(run("gh", "issue", "comment", known[title], "--body", body).strip())
        else:
            print(run("gh", "issue", "create", "--title", title, "--label", "bug", "--body", body).strip())


if __name__ == "__main__":
    main()
