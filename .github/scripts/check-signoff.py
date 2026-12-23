#!/usr/bin/env python3
"""Checks that every commit of a range is signed off (DCO).

CONTRIBUTING.md asks for a `Signed-off-by: Name <email>` line in every
commit (`git commit -s`). Usage: check-signoff.py <range>, a git range
such as origin/main..HEAD. Merge commits are left out: git writes them.
"""

import re
import subprocess
import sys

SIGNOFF = re.compile(r"^\S.* <\S+@\S+>$")
# Hash, subject and one sign-off per line, commits split by a NUL.
FORMAT = "%h %s%n%(trailers:key=Signed-off-by,valueonly)"


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: check-signoff.py <range>", file=sys.stderr)
        return 2
    log = subprocess.run(
        ["git", "log", "-z", "--no-merges", f"--format={FORMAT}", sys.argv[1], "--"],
        check=True,
        capture_output=True,
        encoding="utf-8",
        errors="replace",
    ).stdout
    commits = [commit.splitlines() for commit in log.split("\0") if commit]
    unsigned = [
        commit[0]
        for commit in commits
        if not any(SIGNOFF.match(line) for line in commit[1:])
    ]
    if unsigned:
        print("Commits without a `Signed-off-by: Name <email>` line (CONTRIBUTING.md):")
        for commit in unsigned:
            print(f"  {commit}")
        print("Sign them all with `git rebase --signoff origin/main`, then push again.")
        return 1
    print(f"sign-off ok: {len(commits)} commits")
    return 0


if __name__ == "__main__":
    sys.exit(main())
