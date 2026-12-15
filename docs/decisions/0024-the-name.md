# 0024 — The name ae, and no family names

- **Status:** Accepted
- **Date:** 2026-12-15

## Context

The editor was called **nas**. The name said nothing about what the
editor is for, and searching for it finds network storage. It had also
become a family name: every crate was `nas-something`, and so was the
Emacs package the keys came from. With the platform of pieces
(`0019-platform-of-pieces.md`) that would get worse: a piece called
`nas-x` looks official, and any other looks second-class, because of
its name alone.

## Decision

1. **The editor is called ae**, pronounced "ash", like the letter æ
   that joins the two. It reads as **author & editor**: the person and
   the tool that joins them, and the authorship the history records.
   The motto is **"Nothing Acts Silently"** — its initials keep the old
   name.
2. **"æ" is the mark, "ae" is the name written and typed.** The
   ligature is only for the visual identity: the README header and,
   later, the logo. Everywhere else the name is plain ASCII: the
   interface, messages, help and docs, as well as the command, the
   directories (`~/.config/ae/`, `.ae/`), the variables (`AE_*`) and the
   repository.
3. **Both are always lowercase**, even at the start of a sentence, like
   "git". In the lowercase æ the a and the e share the middle stroke:
   one stroke, two authors.
4. **No family names.** A piece is named for what it does, or has a
   proper name of its own. It never carries the editor's name, so
   nothing looks official by its name.
5. **`ae-` on a crate means "internal part of the core"**, not "an
   official piece": `ae-text`, `ae-keys`, `ae-history`, `ae-commands`,
   `ae-config`, `ae-translations`. Pieces never get it. `ae-syntax` and
   `ae-mcp` have it only while they live in the core, and lose it when
   they become pieces.
6. **Every crate is `publish = false`** for now: they are internal
   parts, with no stable API to offer on crates.io.
7. **The key system is called zigen** (字根, "character root"), the
   term the Wubi input method uses for the parts a character is typed
   from — what the radicals of `docs/keys.md` are. It is a proper name,
   so it follows rule 4, and it will move to its own repository. Until
   then it stays in `ae-keys`.

## Consequences

- The old directories are renamed on the first run that uses them, and
  that is said once. With both the old and the new, the new one is
  used, nothing is touched, and it warns once (`docs/config.md`,
  "Coming from nas").
- `ae hook` and `ae --mcp` move the history too. They often run before
  the editor does, and would otherwise start an empty history beside
  the old one. They have nobody to tell, so the next run that can shows
  the notice.
- The old variables (`NAS_*`) work for now, with a one-time warning.
- `ae hooks install` replaces the hooks that call `nas hook`. An MCP
  server registered by hand has to be registered again (`docs/mcp.md`).
- The history of a project is found by the path of its directory, so
  renaming a project's own directory still leaves its history behind,
  as before this ADR.
- Older ADRs, the phase 3 benchmark and `bench/` keep the old name:
  they are a record, and `bench/` builds a commit from before the
  rename.
