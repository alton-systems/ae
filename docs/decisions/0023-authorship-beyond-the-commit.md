# 0023 — Authorship beyond the commit, and layers over the text

## Status

Proposed (2026-12-14). The decisions below were made by Gabriel; this
ADR records them before any code. Nothing is implemented yet. Which
existing commit format to adopt (§6) is deliberately left open.

## Context

nas knows who wrote each change while it happens: the journal records
an author for every edit (ADR 0005 §1), with a level of evidence when
the change was observed through an agent's hooks (ADR 0009 §4).
`Ctrl+t a` shows it as a file's history in an overlay, and the review
(ADR 0008) shows it per hunk.

That knowledge stops at two edges:

- **The commit.** Once a change is committed, git records only the
  commit's author — one person for every line, whoever or whatever
  typed them. nas's authorship stays in nas's local history; it doesn't
  travel with the repository, and other people and tools never see it.
- **The text.** Authorship shows only when asked for (`Ctrl+t a`, the
  review), never next to the line being read or edited. And it isn't
  the only thing nas will want to show over the text: review state,
  notes (ADR 0020 §4), diagnostics later. Each inventing its own way
  onto the screen would crowd it and make every one of them look
  different.

## Decision

### 1. Blame on the cursor line

The line under the cursor shows its authorship — who wrote it (the
user, an agent and its session, external) and when — without opening
anything, in the spirit of an editor's inline git blame. It is drawn
as one of the layers of §5.

### 2. A per-commit manifest, via a post-commit hook

A git `post-commit` hook, installed by nas (alongside the agent hooks
of `nas hooks install`, ADR 0009 §5), writes a **manifest** for each
commit: for the lines the commit adds or changes, who wrote them
according to nas's journal, with the evidence level. The commit itself
is untouched.

### 3. A second blame layer, from `git blame`

For lines nas has no record of — written before nas, on another
machine, or by someone else — authorship falls back to `git blame`:
the commit and its author. The two layers stack: nas's record (who
typed it, person or agent) when there is one, git's (which commit,
which person) under it.

### 4. Export through git notes: `refs/notes/nas`

The manifest is attached to its commit as a **git note** under
`refs/notes/nas`. Notes don't change any commit's hash and are ignored
by tools that don't read them. Reading notes back (from a clone, or
from a teammate's commits) fills the same blame layer as nas's own
journal.

**Sharing notes is never automatic.** git doesn't push or fetch
`refs/notes/*` by default, and nas doesn't change that (no refspec
added behind the user's back): an explicit **`nas notes push`** and
**`nas notes fetch`** send and receive `refs/notes/nas`, and are
documented with the feature. Authorship leaves the machine only when
the user asks.

**What you asked an agent is never in a note**, nor in any other export
(ADR 0009, amendment of 2026-12-25): ae keeps it in `prompts.jsonl`, for
this machine only.

### 5. Layers sharing one presentation

Authorship, review state, notes and — later — diagnostics are
**layers** over the text, drawn through **one presentation**: the same
places on screen (gutter marks, a line's end, the echo area for the
cursor line), the same way of switching each layer on and off, and the
same priority rules when two layers mark the same line. Syntax
highlighting stays the base under all of them (ADR 0010 §4).

A new layer plugs into that presentation instead of drawing its own.

### 6. Adopt an existing commit format; don't invent one

The manifest's format is **an existing one, not nas's own**: either
**git-ai** or **Agent Trace**, both made to record which lines of a
commit an agent wrote. Adopting one means other tools can read what nas
writes, and nas can read what they write.

Which one is chosen with the implementation, against these criteria:

- licence compatible with nas (ADR 0012);
- line-level (or range-level) granularity;
- room for the agent, its session and an evidence level (ADR 0009 §4)
  without breaking the format;
- fits storage in git notes (§4);
- maintained, and read by other tools.

If neither fits, that is a reason to come back to this ADR, not to
invent a format quietly.

## Open questions

- The format (§6).
- The cursor-line blame's exact place and look (§1), and whether it's
  on by default.
- How the manifest maps journal entries to committed lines when the
  committed text differs from what nas saw (edits outside nas between
  the last save and the commit).

## Consequences

- Authorship outlives the local history: a clone that has fetched the
  notes (`nas notes fetch`) knows which lines an agent wrote.
- nas writes to the repository's git metadata (notes) for the first
  time — only under `refs/notes/nas`, never commits or other refs.
- A shared layer presentation has to exist before the second layer
  that needs it; authorship is the first.

## Out of scope

- Rewriting history or commit messages to carry authorship.
- Hosting-side display (forges showing the notes).
