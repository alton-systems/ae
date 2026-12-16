# 0017 — Search and replace

## Status

Accepted (2026-12-14), with PR 3. The plan was approved by Gabriel
(2026-12-13), with the decisions recorded below, and implemented in
three PRs — see "Plan of PRs". PR 1 delivered the engine, the history
support and the `replace` tool, with no new UI. PR 2 delivered the
`Space r` prompt, the live preview, the confirm step and `>replace`.
PR 3 delivers review grouping and wraps the preview with soft wrap
on. Where a PR settled something the plan left open, or differs from
it, the section says so under "PR 2:" or "PR 3:".

## Context

`Space r` has been reserved since docs/keys.md was written, with the
note that replace "needs an interactive per-occurrence confirm flow,
bigger than a single input line" (docs/keys.md §7). Three things were
decided before any design:

- Replacing many occurrences at once is **one** change: one entry in
  the history (as far as a reader is concerned), one undo, one group
  in the review — never N separate edits.
- A **live preview** shows what will change before confirming, and
  nothing touches the buffer until then. `Esc` at any point leaves
  the buffer untouched.
- Pillar 1: the same typed contract for a person (palette, `Space r`,
  `>replace`) and for an AI (the `replace` MCP tool), with AI
  replaces recorded with AI authorship and reviewed like any AI edit.

Three facts about the code shaped the design:

1. Every edit consumer assumed one contiguous region per change:
   `describe_transaction`, `TextChange`, `JournalEntry`,
   `Cursor::after_change` and the syntax-highlight sync. A helix
   `Transaction` with N regions is one undo step for free, but
   describing it as one region (first match start to last match end)
   would journal the untouched text in between as removed/inserted —
   wrong authorship, and a journal line as big as the span.
2. The review (ADR 0008) diffs against a checkpoint, not against
   journal entries: 12 replaced matches spread over a file show up as
   up to 12 diff hunks. Grouping them needs the journal to know which
   entries came from one operation.
3. `nas-term` never executes through `nas_commands::Registry`
   (ADR 0013 §1, ADR 0009 §3) — unifying the two command catalogs is
   issue #52. "The same path" is therefore one engine and one query
   type in `nas-editor`, called by every entry point, not one
   dispatcher.

## Decision

### 1. Flow and keys (PR 2)

`Space r` (leader, Visual only, like every leader key) opens a prompt
in the echo area with two fields, search and replacement, laid out
like the command line's argument mode (docs/keys.md §5.9):

```
replace  foo█  →  bar                                    3 of 12
M-x regex · M-c case: smart · M-w word · in selection · RET all
```

**Editing the fields:**

| Key | Effect |
|---|---|
| characters / `Backspace` | edit the focused field; the preview updates live |
| `Tab` / `Shift+Tab` | switch field |
| `Enter` in search | move to replacement |
| `Enter` in replacement | **replace all** — the preview already showed every change, and it's one undo |
| `Alt+Enter` (either field) | enter the step-through confirm step, below |
| `Alt+x` | toggle regex |
| `Alt+c` | cycle case: smart → sensitive → insensitive |
| `Alt+w` | toggle whole word |
| `Up` / `Down` | history of past queries, per project |
| `Esc` | cancel; buffer untouched |

**Confirm step** — a mode with bare keys, like `[review]` and
`[resize]`, starting at the first match at or after the cursor:

| Key | Effect |
|---|---|
| `RET` | accept this match, go to the next (same radical as `review-accept`) |
| `u` | skip this match, go to the next (same radical as `review-reject`) |
| `k` / `l` | next / previous match without deciding |
| `a` | accept every remaining match and apply (`a` = "whole", as an object) |
| `U` | skip every remaining match and apply what was accepted (Shift intensifies `u`) |
| `Tab` | back to the fields (decisions are kept only if the query didn't change) |
| `Esc` | cancel everything; buffer untouched |

When no undecided match is left, the accepted ones are applied as one
transaction and the prompt closes.

**Every key above lives in keymap tables** (`[replace]` for the
fields, `[replace_step]` for the confirm step, in `default.toml`),
never hardcoded: the review/history keys may be redesigned after this
feature, and the confirm step should follow whatever review uses.

PR 2: the exceptions are `Esc` (cancel) and `Backspace`/typed
characters, fixed in `nas-term` — the same reasoning as `[resize]`'s
and `[review]`'s own `Esc`: no remap may leave the prompt with no way
out or no way to type. The tables hold `nas_keys::ReplaceAction` names
(`replace-next-field`, `replace-accept`, ...), not modal `Action`s:
the prompt isn't a modal state, so they never enter the palette, and
an action put in the wrong table is a keymap error. `Shift+Tab` needed
a new key code, `<backtab>`. In the fields, a key `[replace]` doesn't
claim is typed into the focused field; in the step, a key
`[replace_step]` doesn't claim does nothing. The option line shows each
option with the key the keymap binds to it now (so a remap shows), the
case label reads `smart`/`exact`/`ignore`, and `Enter`'s label follows
the focused field ("replacement" in search, "all" in replacement).
`Space r` is `Action::PromptReplace`, named `replace` — the palette
entry presses the same key.

**Alt collisions.** `[universal]` binds `j ; k l f Q s i e r /`, and
`[insert]`/`[visual]` bind `M-SPC` and `M-w` (toggle wrap). `x` and
`c` are free. `Alt+w` is reused deliberately: `w` is already nas's
"word" unit, and prompts swallow Alt keys (no universal fallback while
a prompt is open), so it can't reach the wrap toggle from inside the
prompt. `b` stays free for docs/keys.md §10 (the open question of
moving switch-buffer to `Alt+b`). Alt is the "toggle between two
things" class (docs/keys.md §4), which is exactly what these keys do.

`Space r` in the read-only review buffer is refused with a message,
like any other edit there.

### 2. Options

- **Literal by default.** Literal and regex go through one engine: a
  literal pattern is the escaped regex (`helix_core::regex::escape`).
- **Regex** (`Alt+x`) with replacement syntax: `$1`, `${name}`,
  `${1}`; `$$` for a literal `$`; `$name` takes the longest run of
  `[A-Za-z0-9_]` (so `$1a` is the group named `1a` — write `${1}a`),
  the same rule as the `regex` crate; `$` followed by anything else is
  literal; `\n` becomes the document's own line ending, `\t` a tab,
  `\\` a backslash; any other `\x` stays as written. A reference to a
  group the pattern doesn't have is an **error**, never silently
  empty; a group that exists but didn't take part in a match expands
  to empty. In literal mode the replacement is verbatim.
- **Case** (`Alt+c`): `smart` (default) → `sensitive` → `insensitive`.
  Smart is case-insensitive unless the pattern has an uppercase
  letter; in regex mode the character after a `\` doesn't count, nor
  does the property name in `\p{Lu}`/`\P{Lu}`.
- **Whole word** (`Alt+w`): a match whose first character is a word
  character (Unicode alphanumeric or `_`) must not be preceded by one;
  a match whose last character is a word character must not be
  followed by one. An edge that is itself punctuation needs no
  boundary, so whole-word `-foo` still matches in `x-foo`. Checked
  after matching (the engine has no look-around), identically for
  literal and regex. Known edge: a rejected match can hide an
  overlapping valid one that the leftmost-first search never reports;
  accepted as rare.
- Regex compiles with `multi_line` (`^`/`$` per line) and `crlf` (`$`
  matches before `\r\n`), so CRLF files behave like LF ones.
- All options are shown on the prompt's second line as catalog
  labels, highlighted when on.

### 3. Scope

The whole buffer by default; only the active selection when one exists
as `Space r` is pressed (the prompt says "in selection"). Look-around
assertions (`^`, `$`) see the whole text, not only the scope, so `^`
never matches mid-line at the start of a selection. Matches are tied to
`Document::revision()`: if the buffer changes under an open prompt
(external reload), they are recomputed before anything is applied.

PR 2: the selection is cleared while the prompt is open (the cursor
moves from match to match, and a live anchor would stretch the
selection with it); `Esc` restores the cursor, selection included.
Recomputing under an open confirm step drops its decisions — the
matches they were about no longer exist as such.

**Project-wide replace is out of scope** — a later ADR or amendment.
Undo is per document, so a cross-file "one undo" needs an automatic
checkpoint before the replace (a history decision of its own); files
not open as buffers, the save policy and `.gitignore` walking are new
questions; and the per-file go/no-go belongs in the review window
(ADR 0008, ADR 0015 PR 2). This ADR lays the ground for it: the query
type, the engine, and a journal group id that can later span files.

### 4. Preview (PR 2)

Built at render time; the rope is never touched. Per visible line,
`ui::styled_line` gets the `(range, replacement)` pairs and draws the
old text with its syntax colors plus strikethrough and dim, then the
new text right after it in a new theme scope `ui.replace.new`; the
current match in `ui.replace.current`. In the confirm step, accepted
matches show only the new text, skipped ones only the old text. Before
the replacement field has text, matches are only highlighted. While
the prompt is open the cursor lives in the echo area, so line wrap can
run on the composed display line without mapping display columns back
to document columns; scrolling only keeps the current match's line
visible. Only the active window shows the preview.

PR 2: two things settled differently. **Wrap** (PR 3 revised what
PR 2 shipped): with soft wrap on, a logical line a match touches is
composed whole — old text struck through, new text after it — and the
composed text is wrapped like any other line, so nothing the
replacement adds is hidden; the gutter numbers the composed rows, and
the confirm step's cursor sits on the current match's old text. Only
the drawing changes: scrolling and cursor movement still follow the
real text, and if the composed rows push the current match past the
bottom, the top rows are dropped so it stays in view. With wrap off,
a row the new text makes longer runs past the window's edge like any
other long line. A replacement containing a line break shows it as
`⏎`, staying inside its logical line. **Scrolling** moves the
window's cursor to the current match (restored by `Esc`), so the existing "keep the cursor visible"
logic does it, with no second scroll path. Styling: a non-current
match being only highlighted is underlined; the current one, and a
current match whose replacement is empty (a deletion), get
`ui.replace.current` on the old text. The `ui.*` scopes are written
as quoted keys in `theme.toml` (`["ui.replace.new"]`), and theme styles
gained a `reverse` field, which `ui.replace.current` uses by default.

The prompt shows "3 of 12" (the match nearest at or after the
cursor), "3 of 10000+" past the cap (§9). Zero matches: "no matches"
in the warning color, `Enter` stays in the prompt. Invalid regex or an
unknown group: the error in the error color (`ReplaceError::catalog_key`,
§8), the preview is cleared and `Enter` does nothing — never a panic.

### 5. One transaction, sequential changes

`Document::apply_replacements(&mut Cursor, &[Replacement])` builds
**one** `Transaction::change` over every match (sorted, non-
overlapping), applied once: one undo step. Replacements whose text
equals what they replace are left out; an empty list commits nothing.
Out-of-order or out-of-bounds entries (a stale list) are skipped with a
`tracing` warning — a guard, not a supported input.

`describe_transaction` now returns `Vec<TextChange>`: one per separate
region (a run of `Delete`/`Insert` with no `Retain` in between), in
document order, in **sequential coordinates** — each change's
`from`/`to` are offsets in the text as it is after the earlier changes
in the list. Replaying the list one change at a time reproduces the
transaction exactly, so the journal, the syntax-highlight sync
(`Buffer::sync_highlighter`), `Cursor::after_change` and the review's
`attribute_hunk` replay all keep handling one contiguous region at a
time, unchanged. `revision` advances by one per change, keeping the
"`revision_before + changes.len()`" check of the highlight sync valid.
`Document::undo` returns `Option<Vec<TextChange>>` for the same reason:
undoing a replace-all is one step with many regions.

Step-through also ends in **one** transaction: decisions are a
`Vec<Option<bool>>` until the confirm step finishes; only then are the
accepted matches applied, together.

### 6. Journal groups

`JournalEntry` gains `group: Option<String>`, omitted from the JSON
when `None` (so ungrouped lines keep their exact old shape) and read as
`None` from older journals. `Journal::record_group` writes one entry
per region, all with one fresh id (`<nanos>-<pid>-<counter>`, unique
across `nas-term` and `nas --mcp` writing the same journal):

- a group never enters the "open entry" slot, so it is never merged
  with contiguous typing before or after it (ADR 0005 §2);
- it is written immediately, in one locked write, so an abrupt exit
  can never leave half a group in `journal.jsonl`;
- no-op changes are dropped; nothing left means no group.

A replace is journaled with command `replace` and the author of whoever
ran it (`User` from the editor, `Ai { .. }` from the tool). PR 2: a
replace from the editor is a group even when it changes one region —
one match is still one replace, and must not merge with typing. Undoing it
produces a new group with command `undo` (ADR 0005 §1: undo is
journaled too). A single-region undo keeps the old, ungrouped path.

### 7. Review groups (PR 3)

A review hunk belongs to group G when every journal entry touching it
(after the same remapping `attribute_hunk` already does) belongs to G.
All hunks of one group get a single header — "replace 'foo' → 'bar' ·
12 matches · author" — accept marks all of them, and reject restores
all of them in **one** transaction, under the same "still exactly what
was left" check as today (ADR 0008 §3). Hunks with mixed origins stay
on their own. `h k`/`h l` move between groups.

PR 3:

- **Membership** comes from the same walk over the journal as
  authorship (`nas_history::hunk_origin`, which `attribute_hunk` now
  wraps): each span also remembers its entry's group, and a hunk is
  G's when the spans touching it carry G and nothing else.
- **Header and order.** The header text comes from
  `nas_history::journal_group_summary`: command, author, entry count,
  and the removed/inserted text when every entry has the same (a
  literal replace). A regex replace, whose matches differ, reads
  "replace · 12 matches · author". Any other group — an undo of a
  replace — reads "undo · 12 changes · author". Quoted texts are kept
  on one line and cut at 40 characters. A group's hunks are moved
  next to each other, at the place of its first hunk, even when a
  mixed hunk sits between them. Each hunk keeps a short "· line N"
  sub-header, so the cursor and `g h` still have a place to point.
- **Reject's check is by position**, per hunk: each hunk's "after"
  text must still sit exactly where the review found it. The
  single-hunk check — the "after" text must occur exactly once in the
  file — can't work for a group: a replace leaves many identical
  lines. If any hunk fails, the whole group is refused and nothing
  changes. The restore is one `apply_replacements` transaction,
  journaled as one `review-reject` group.
- **Navigation.** `h k` from above the first hunk (the summary line)
  now lands on the first stop instead of skipping it.

### 8. The command contract

- **One query type** in `nas-editor`: `ReplaceQuery { pattern,
  replacement, regex, case: CaseMode, whole_word }`, compiled once
  (`ReplaceQuery::compile → CompiledQuery`, where every error is
  caught), then `Document::find_replacements(&CompiledQuery, scope,
  limit) → Replacements` (read-only) and
  `Document::apply_replacements`.
- **Errors**: `ReplaceError` (`EmptyPattern`, `InvalidRegex(detail)`,
  `UnknownGroup(name)`) with an English `Display` (logs, the MCP
  tool's error text) and `catalog_key()`/`catalog_args()` for anything
  shown in the editor (ADR 0016 §2). `detail` is the regex parser's own
  one-line reason, untranslated.
- **The `replace` tool** (`nas-commands`, exposed to the AI): `path`,
  `pattern`, `replacement`, `regex`, `case`
  (`smart`|`sensitive`|`insensitive`), `whole_word`, `line_range`
  (like `edit`), `expected_count` — refuse, changing nothing, unless
  exactly that many matches are found — and `save`. **Effect follows
  `edit`** (decided by Gabriel): `save` defaults to `true`, so the
  effect is `WriteFile` and needs approval; with `save: false` it is
  `WriteBuffer`. Both commands share one `effect_for_save`. Nothing
  matching is an error (`PatternNotFound`), as is a count mismatch
  (`CountMismatch`) and an invalid pattern (`InvalidPattern`). The
  result is `{ count, lines, saved, warning? }`, rendered by `nas-mcp`
  as one line. The AI's replace is one journal group with
  `Author::Ai`, triggers the automatic session checkpoint like any
  write (it's effect-based), and so shows up in the default review.
- **`tools/list` budget**: the tool's schema was cut to ~1100
  characters (no doc comments leaking into `schemars`, descriptions
  only where a field name says too little); the budget test in
  `nas-mcp` was raised from 5500 to 6300 to keep its ~12% margin.
- **`>replace`** (PR 2): one free-text argument in sed form,
  `/pattern/replacement/flags` — any delimiter, `\` escapes it; flags
  `r` regex, `c` sensitive, `i` insensitive (none = smart), `w` whole
  word. It shows the same preview while typing; `Enter` replaces all.
  With an empty argument it opens the `Space r` prompt. The palette
  entry and the `Space r` key are the same `replace` action.
  PR 2: the closing delimiter and the flags are optional
  (`/foo/bar` works; until the second delimiter is typed, `/foo` only
  highlights, like the prompt's search field). A letter, digit, space
  or backslash can't be the delimiter, and an unknown flag is an
  error; both show on the command line's signature line, next to
  where the count goes, and `Enter` doesn't close it — the same for
  an invalid pattern or no matches. Typing `replace ` in the palette
  enters the same argument mode (the palette hides the buffer, so the
  preview isn't visible there, but `Enter` behaves the same).

### 9. Engine and performance

- **Engine**: `regex-cursor`, through `helix-stdx` — the same engine
  helix's own search uses, matching straight over the `Rope` (no copy
  into a `String`), linear time (no backtracking, so a pathological
  pattern can't hang the editor). `helix-stdx` is added as a direct
  git dependency at the same tag as `helix-core` (decided by Gabriel),
  used only inside `nas-editor` (`replace.rs`), like every helix crate
  (ADR 0001). The compiled NFA is capped at 10 MiB; a pattern over it
  is an invalid regex. Licenses: `helix-stdx` is MPL-2.0,
  `regex-cursor`/`regex-automata` MIT or Apache-2.0 — all already in
  the lockfile, `cargo deny check licenses` passes.
- **Incremental** (PR 2): matches are recomputed whenever the query
  changes — the search, an option, **or the replacement** (PR 2: the
  engine expands each match's replacement while it finds it, and
  splitting "find" from "expand" wasn't worth it, given the numbers
  below). An unchanged query costs nothing; the visible matches are
  found by binary search over the kept list.
- **Cap**: 10,000 matches kept for the preview ("10000+"); replace-all
  recomputes without the cap at confirm time, and the final message
  gives the real count.
- **Debounce**: synchronous under ~1 MB; above it, ~50 ms after the
  last keystroke via the event loop's poll timeout. PR 2 measured the
  search (release build, a Rust-like file): 250 KB — 2.9 ms for 7,812
  matches; 1 MB and 4 MB — about 3–4 ms, capped at 10,000 matches;
  a pattern with no match scans 4 MB in 0.65 ms. The cap bounds the
  cost, so the threshold stays at 1 MB as decided, as a safety margin
  for slower machines and debug builds rather than a measured need.

## Plan of PRs

1. **Engine and history** (`etapa-replace-1`, this PR): `replace.rs`
   (query, options, template, matching), `find_replacements`/
   `apply_replacements`, `describe_transaction`/`undo` returning a list,
   journal groups, `nas-term` journaling a batch undo as a group, the
   `replace` tool. No UI; `Space r` stays reserved in docs/keys.md.
2. **`Space r` prompt, live preview, confirm step, `>replace`**
   (`etapa-replace-2`): the keymap tables, the sed-form parser,
   rendering, theme scopes, catalogs, docs/keys.md (`Space r` from
   reserved to §5.6, its keys in §5.11).
3. **Review grouping** (§7) (`etapa-replace-3`), plus wrapping the
   composed preview line when soft wrap is on (§4).

## Out of scope

Project-wide replace (§3), `.` repeating a replace, multiple cursors.

## Definition of done

- One replace = one undo step = one journal group = one review group,
  whether replace-all or step-through, whoever runs it.
- `Esc` anywhere leaves the buffer's revision unchanged.
- Every user-facing string through the catalog; every `ReplaceError`
  variant has an English key (exhaustive test).
- `cargo fmt`, `cargo clippy -- -D warnings`, `cargo test --workspace`,
  `cargo deny check licenses`.

## Consequences

- `TextChange` consumers now receive lists for some edits; all of them
  already consumed a queue (`take_pending_changes`), so only `undo`'s
  return type changed at call sites.
- The journal grows with the number of matches (one small line per
  region) — a replace-all on 100,000 matches writes 100,000 lines.
  Proportional and append-only; revisit only if it shows up in
  practice.
- A third helix crate is a direct dependency; it moves in lockstep with
  `helix-core`'s tag.

## Amendment: regex is `Alt+r` (2026-12-16)

The regex toggle moves from `Alt+x` to `Alt+r`, as in VS Code.
