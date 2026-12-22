# 0018 — Multiple selections

## Status

Proposed. The plan was approved by Gabriel (2026-12-14), with the
decisions recorded below; it is implemented in two PRs — see "Plan of
PRs". PR 1 delivers the model, editing with many cursors, rendering
and the `| k`/`| l`/`| n`/`| j`/`| ;`/`| d` keys. PR 2 delivers the
pattern-based commands.

## Context

Multiple selections (multi-cursor) is the last feature before the
full-day test. References: Kakoune and Helix (selection-first editing),
and VS Code's Ctrl+d. Two things were decided before any design:

- An edit with many cursors is **one** transaction: one undo step,
  one journal group (the groups of ADR 0017 §6), one block in the
  review.
- `Esc` collapses back to a single cursor, the primary one.

Facts about the code that shaped the design:

1. `nas_editor::Cursor` was pulled out of `Document` by ADR 0015 §1:
   a `Copy` value — `position` plus an optional `selection_anchor` —
   that every movement and editing method takes explicitly, and that
   `Cursor::after_change` maps through another window's edit.
2. helix's `History` already stores the selection before each edit
   with the inverse transaction (`commit_revision` calls
   `.with_selection(original.selection)`), but nas never read it back:
   undo only clamped the cursor.
3. ADR 0017 made every consumer of a `TextChange` handle many regions
   per edit, in sequential coordinates (`describe_transaction`), and
   added journal groups and review groups.
4. Paste ran one transaction per character: undoing a paste took one
   `u` per character. That is a bug, fixed here for one cursor too.

## Decision

### 1. Model

`Cursor` stays a single range. A new `nas_editor::Cursors` holds the
ranges of one window:

```rust
pub struct Cursors {
    ranges: Vec<Cursor>, // sorted by start, never overlapping, never empty
    primary: usize,
}
```

Not helix's `Selection`, for three reasons: helix types stay behind
`nas-editor` (ADR 0001), and `Window` lives in `nas-term`; helix's
`Range` cannot tell "a selection was started but is still empty"
(`s` and no movement) from a plain cursor, which nas's
`Option<usize>` anchor can; and `Cursor` stays `Copy`, so
`after_change` and every single-range caller are unchanged. Inside
`nas-editor` the ranges convert to a helix `Selection` to build
transactions and to store the selection in the undo history.

**Invariants.** The ranges are sorted and disjoint; either every range
has an anchor or none does (`s` sets it on all of them, and a new
cursor copies the primary's shape, as in Helix); there is always at
least one range.

**Merging** (`normalize`, after every move or edit): two selections
merge when they overlap; equal points merge; a point strictly inside a
selection merges into it. Selections that only touch (`[0,3)` and
`[3,5)`) stay separate, as in Helix — adjacent matches must stay
apart. A merged range is the union of both, keeping the direction of
whichever was primary (else the earlier one); the primary follows its
range through sorting and merging.

**Mapping.** The editing window's own ranges are placed by the edit
itself: after an insertion each cursor sits after the text it typed,
after a deletion at the start of what it removed, exactly as one
cursor does today. Every *other* window maps each of its ranges
through the edit with the ADR 0015 rule (`Cursor::after_change`), then
normalizes. With many changes and many ranges that would cost N × M,
so `Cursors::after_changes` walks both sorted lists once; a test
checks it against the per-change path.

### 2. Keys

One bare key, `|`, opens a prefix, `[prefixes.selections]`, declared
`"|" = { prefix = "selections", rearm = ["k", "l", "n", "j", ";"] }`
(`repeat = true` until the re-arm amendment below). It looks like a
text cursor, the way `/` looks like a cut (see the prefix amendment
below; PR 1 shipped it on `v`). No Alt keys, so nothing can collide
with `[universal]` or the `/` split prefix. Inside the prefix the radicals
keep their meaning:

| Keys | Action | Why | PR |
|---|---|---|---|
| `\| k` / `\| l` | add a cursor on the line below / above | direction radicals | 1 |
| `\| n` | select the word under each cursor; with a selection, add the next occurrence of the primary's text | **n**ext; VS Code's Ctrl+d | 1 |
| `\| j` / `\| ;` | make the previous / next selection primary | left/right = earlier/later in the document | 1 |
| `\| d` | remove the primary selection | `d` = delete, applied to the selection, not the text | 1 |
| `\| N` | select every occurrence of the primary's word or text | Shift intensifies (rule 3) | 2 |
| `\| f` | select every match of a pattern inside the selections | `f` = search, as in `Space f` | 2 |
| `\| /` | split each selection into its lines | `/` = divide, as in the split prefix | 2 |
| `\| RET` / `\| u` | keep / remove the selections matching a pattern | accept/reject radicals of review and the replace step | 2 |

**`rearm = [...]`** is a generic keymap property of a prefix: after
one of the listed keys runs, the prefix stays armed (its which-key
hint stays up, listing only those keys), so `| k k k` adds three
cursors. The first key after `|` sees the whole table and follows the
usual prefix rule (an unknown key cancels). Once re-armed, only the
listed keys stay in the prefix; any other key disarms it **and runs
normally** — `| k k d w ;` deletes a word at three cursors, `| k k u`
undoes, `| k k Enter` enters Insert. This deliberately differs from
`[resize]`, where an outside key does nothing: here the next key is
almost always an edit. `Esc` disarms.

*Re-arm amendment (PR 2).* PR 1 declared the prefix `repeat = true`:
after **any** of its keys it re-armed, and the whole table stayed
live. That already made `| k k d w ;` remove the primary instead of
deleting a word, and PR 2's `| RET` / `| u` would have turned `| k k
Enter` and `| k k u` into pattern prompts. So the flag became a list:
only the keys that create or move cursors (`k l n j ;`) re-arm. `d`
(remove the primary), and the PR 2 keys `f RET u N /`, work right
after `|` and leave the prefix disarmed.

**`Esc` cascade**, one cancellation at a time (docs/keys.md §5.3):
pending key → several cursors collapse to the primary, which keeps its
selection → the selection clears.

**Review.** A prefix whose every binding is blocked in `[review]` is
blocked too, so `|` warns there, like the verbs.

**`| k`/`| l`** move the primary's shape one logical line down/up — the
anchor and the head each keep their visual column, clamped to the
line's end like `move-down` — and the copy becomes the primary, so the
next `k` continues from it. At the edge of the buffer nothing is
added, and the echo area says so.

**`| n`**: with no selection, every cursor selects the word under it
(no word under any: a message). With a selection, the next occurrence
of the primary's text after the last selection, wrapping around the
buffer, is added and becomes primary — whole word when the selection
is exactly a word. When every occurrence is already selected, the echo
area says so.

**From the text (PR 2).** `| N` selects every occurrence of the
primary's text (its selection, or the word under it), matched like
`| n`; the primary stays on its own occurrence. `| /` splits each
selection into its lines, line endings left out; a line the selection
only crosses with nothing on it gives no piece, and the primary is the
piece holding the old primary's head. `| f`, `| RET` and `| u` open
the replace prompt with only its search field (`PromptPurpose` in
`nas-term`): the `[replace]` option keys, the shared history, and the
live highlight over the selections. `| f` turns every non-empty match
into a selection (with no selections, over the whole buffer); `| RET`
/ `| u` keep / remove the selections containing a match. Filtering
needs selections, and never leaves zero: the prompt's first line says
"No selection would be left." and `Enter` keeps the prompt open.
Opening a prompt disarms the prefix (`Machine::cancel_pending`). The
pure functions live in `nas-editor` (`selection_commands.rs`) and
return a new `Cursors` or a `SelectionRefusal`.

### 3. Editing

Every edit builds **one** transaction over all ranges. Regions that
overlap (two cursors in one word with `d w ;`, two on one line with
`d d`) are merged into one region first.

- Insert mode: a typed character, `Enter` (the document's line ending)
  and `Tab` (spaces, when `indent_with_spaces`) go in at every head;
  anchors are cleared, as one cursor does today.
- `Backspace`/`Delete` act per cursor; a cursor with nothing to delete
  is left alone, and cursors that meet merge.
- Verbs with an object: `region_for` runs for each range. With
  selections, verbs act on all of them at once (rule 5). The object
  `a` (whole buffer) is one region.
- **Registers.** The clipboard becomes a register with one part per
  selection. Copy, cut and `d`/`x` with an object store a part per
  range; the system clipboard gets the parts joined with `\n`. On
  paste, when the system clipboard still holds exactly that joined
  text, the parts are used; otherwise there is one part. If the part
  count equals the number of selections, each selection gets its own
  part; otherwise every selection gets the whole text (VS Code's rule,
  easier to predict than cycling). A paste replaces the selections and
  is **one** transaction — for one cursor too.
- **Undo restores every selection** (decided by Gabriel): every edit
  stores the full set of ranges before it, and undo puts them back —
  for one cursor too, so after `u` the cursor is back where the undone
  edit was made, as in Helix and Vim. A range whose anchor equals its
  head comes back as a plain cursor.
- Undo granularity does not change (ADR 0005 §2: one step per
  keystroke); each step covers every cursor.
- `S` (select all) collapses to one range; `.` replays the last
  composite at every selection.

### 4. Journal and review

Typing a word at N cursors is several transactions, one per keystroke.
One group per transaction would split one multi-cursor edit into many
groups, and the review would show them as separate hunks. So **the
group lives as long as the multi-cursor session** (decided by
Gabriel):

- A session starts with the first edit made with more than one cursor
  and ends when the window is back to one cursor (`Esc`, ranges
  merging down to one, a jump) or the window's buffer changes.
- Every edit in the session is journaled under its id, with the
  edit's own command (`insert`, `delete:word-forward`, `paste`, ...).
- **An undo during a session is its own `undo` group**, as ADR 0005
  §1 journals any undo, and the session's group ends: the next edit
  starts a new session group.
- `Journal::record_in_group` keeps the open group's entries, one per
  region, and merges contiguous typing into them with the ADR 0005 §2
  rules applied region by region (same author, command and file,
  within 2 s, each region continuing where its entry ended once the
  regions before it are accounted for). Typing 100 characters at
  1,000 cursors writes 1,000 lines, not 100,000. The open group is
  written by the existing 1 s / 50-entry flush and closed by anything
  that closes the open entry; a crash loses at most the tail of a
  session, never part of one keystroke.

The review needs no change to find the block: every span of the
session carries its id (`hunk_origin`), so its hunks show under one
header, accept marks all of them and `u` restores all of them as one
transaction (ADR 0017 §7). `journal_group_summary` reports no command
when the group's entries have different ones, and the header then
reads "multi-cursor · N changes · author".

### 5. Rendering

Color is reserved for state (`RESERVED_STATE_COLORS`), so primary and
secondary differ by style only. New theme scopes:

| Scope | Default | What it styles |
|---|---|---|
| `ui.selection` | `reverse` | the primary's selection — today's look |
| `ui.selection.secondary` | a muted background, `#51565C` | every other selection |
| `ui.cursor.secondary` | `reverse` | a one-cell block at every secondary head |

Not underline for secondary selections (decided by Gabriel): in nas,
underline already means a link (Markdown) and will mean diagnostics
once LSP lands. The muted background is the selection's colour (the
reversed text colour, `#C9CDD2`) blended about 30% toward the editor
background (`#1E232A`), written in the theme, so a theme can change
it; theme styles gain a `bg` field for it. The primary head keeps the
terminal's real cursor, so it blinks and the others don't; a
secondary head at a line's end draws a reversed space.

Ranges are sorted, so each frame finds the visible ones by binary
search and only styles those. As today, only the active window draws
cursors and selections. The status line shows "3 sel" before
`line:col` whenever a window has more than one range (catalog key
`status-selections`), in each window's own status style.

### 6. Interaction with what exists

- **`Space r`** (PR 2): the scope is the selections themselves, one
  search per range, never a match crossing a range's edge
  (`Document::find_replacements_in` takes a list of scopes; empty
  selections are no scope), and the prompt says "in 3 selections".
  `Esc` restores the whole set; a confirmed replace collapses to one
  cursor, as before. In PR 1, `Space r` with several cursors searched
  the primary's selection only.
- **Palette and command line** dispatch the same `Action` as the key,
  so they behave alike. Per-selection actions — moves, verbs, insert,
  paste, repeat — act on every selection. Jumps collapse to the
  primary first: `goto-line`, `search`, `g g`, the review's `g h`,
  `Page Up`/`Page Down`, opening or switching a buffer, restoring a
  checkpoint, `Space r`. Window and system commands don't touch
  selections.
- **Windows**: other windows on the buffer map their ranges through
  each edit (§1). A split gives the new window only the primary; the
  old window keeps its set. `Buffer::last_cursor` (resuming a buffer
  in a window) keeps only the primary. A reload or an external change
  clamps every range and merges.
- **The AI tools** (`nas-commands`, `nas-mcp`) act by path and never
  see selections; nothing changes for them.

### 7. Performance

Target: **10,000 selections**, the cap ADR 0017 §9 already uses.

- Typing is one transaction with N regions; rope clones are O(1);
  mapping other windows is one linear pass (§1). Syntax-highlight
  sync applies the regions of one transaction to the tree and
  reparses once (`Highlighter::apply_edits`) instead of a parse per
  region or a full reparse past 64 changes. Goal: under 16 ms per
  keystroke at 10,000 cursors in a release build, checked by an
  `#[ignore]` timing test (`bench_typing_at_many_cursors`, run by
  CI's `ae-bench` job since 2026-12-22; the suite keeps a functional
  check, `typing_at_many_cursors_types_at_each`).
- Measured in PR 1 (release, a 10,000-line Rust file, highlight sync
  included): about 4 ms per keystroke at 1,000 cursors and 5.5 ms at
  10,000 with no highlighting, but about 27 ms at 10,000 with
  highlighting — edits spread over the whole file make the
  incremental reparse as costly as a full one. The goal is met
  without highlighting and missed with it at the cap; the timing test
  asserts a 100 ms ceiling. Deferring the reparse to idle time is the
  next step if this shows up in daily use.
- The undo history stores the ranges with every revision: about 16
  bytes per range per keystroke, 160 KB per keystroke at the cap.
- PR 2: anything that would create more than 10,000 selections
  (`| f`, `| N`, `| /`) is refused, changing nothing, with a message
  asking to narrow the selection — never silently truncated. `| k`,
  `| l` and `| n` stop at the cap the same way. `| f` shows the
  refusal on its prompt while the pattern is typed, and `Enter` then
  keeps the prompt open.
- Measured in PR 2 (release, a 10,000-line Rust file, i7-13620H, each
  command making 10,000 selections; `bench_selection_commands_at_the_cap`,
  `#[ignore]`, asserts a 500 ms ceiling, in CI's `ae-bench` job since
  2026-12-22): `| N` about 5 ms; `| f`
  about 7 ms, typing a three-letter pattern with its live highlight
  and status included, then `Enter`; `| /` on one selection over the
  whole file about 7 ms; `| Enter` over 10,000 selections about
  31 ms, typing a five-letter pattern then `Enter` (the confirm runs
  one bounded search per selection). All well under a frame, so no
  command needed a faster path.

## Plan of PRs

1. **Model and editing** (`etapa-multiselect-1`): `Cursors`, the
   multi-range edit and undo methods, mapping other windows, registers
   and paste, session journal groups, rendering and the status count,
   the generic `repeat` prefix flag (now `rearm`, §2), `| k`/`| l`/`| n`/`| j`/`| ;`/
   `| d`, the `Esc` cascade, docs/keys.md §5.12.
2. **Pattern-based selection** (`etapa-multiselect-2`): `| f`,
   `| RET`/`| u` (the replace prompt with only the search field,
   reading `[replace]`, with live highlight), `| N`, `| /`, `Space r`
   over several scopes, the 10,000 cap and its timing numbers.

## Out of scope

Column (box) selection; one selection set spanning several buffers;
selections in the AI tools; `.` repeating a selection command; a count
before `| k` (numbers stay reserved, docs/keys.md §6).

## Definition of done

- An edit with N cursors is one undo step that restores all N
  selections, one journal group per session, one review block.
- `Esc` from N cursors leaves exactly the primary, with its selection.
- Every user-facing string through the catalog.
- `cargo fmt`, `cargo clippy -- -D warnings`, `cargo test --workspace`,
  `cargo deny check licenses`.

## Consequences

- `Window` holds `Cursors`; code that wants "the cursor" reads the
  primary, and code that edits goes through the multi-range methods.
  The single-range `Document` methods stay for callers with one
  cursor (the AI tools, tests, review reject).
- Undo moves the cursor back to the undone edit, for one cursor too —
  a visible change of behavior, intended.
- A paste is one undo step.
- The journal can hold one group spanning many transactions; readers
  that assumed "one group = one transaction" (the review's group
  reject) still work, because a reject restores by position, not by
  replaying transactions.

## Amendment: the prefix moves from `v` to `|` (2026-12-14)

After a day of use, the prefix moves from `v` to `|`, which looks
like a text cursor the way `/` looks like a cut. `v` is free again.
On ABNT2 `|` is Shift + the key left of `Z`. It is in neither layout
diagram (`nas-keys/src/layout.rs`), so the qwerty-abnt translation
passes it through unchanged both ways. It arrives as plain text both
in the legacy encoding (byte 0x7C) and under the Kitty protocol with
only `DISAMBIGUATE_ESCAPE_CODES`, which keeps sending Shift+key as
text — the same path `:` and the capitals already take. Every key
inside the prefix is unchanged; markdown tables write it `\|`.

## Amendment: keys follow zigen (2026-12-16)

`| Tab` is the next occurrence (was `| n`), `| a` every occurrence (was
`| N`), `| u` removes the primary (was `| d`), and `| U` removes the
matching selections (was `| u`): `u` refuses, and Shift intensifies.
`| !`, "the opposite", inverts the selections. The keys
that re-arm the prefix are `k l Tab j ;`. The actions are the same.
crates/zigen/SPEC.md §5.12 has the table.
