# 0015 — Windows (splits)

## Status

Accepted (approved by Gabriel).

## Context

`nas` has only ever shown one buffer at a time
(`App.active: usize` indexing `App.buffers: Vec<Buffer>`). `docs/
keys.md` §5.8 already reserved `Alt+j`/`;`/`k`/`l` for "go to the
window to the left/right/below/above", and §7 recorded why it wasn't
implemented yet: "`nas-term` doesn't have multiple panes". The review
mode ADR (0008), §6 "Out of scope", explicitly deferred showing the
review beside the edited code to this same dependency: "depends on
windows (ADR 0006 §8, out of phase 3, only after the decision)". This
step delivers that decision: split the screen into windows, each with
its own cursor/selection/scroll over a buffer, the way Emacs/Helix do.

## Decision

### 1. Data model

`nas_editor::Document` used to own `cursor: usize` and
`selection_anchor: Option<usize>` directly — every movement method
(`move_left`, `goto_line`, `region_for`, ...) read/wrote those fields
on `self`. That makes two windows on the same buffer impossible: they
need two independent cursors over the same text/history.

A grep across the workspace confirmed **no consumer outside
`nas-term`** uses `Document`'s cursor API — `nas-commands`/`nas-mcp`
only read content by path (`Workspace::document`/`full_text`), never
`cursor_offset`/`move_*`/`region_for`. The blast radius stays
contained to `nas-editor` (the public API) plus `nas-term` (its only
caller).

- A new `nas_editor::Cursor { position: usize, selection_anchor:
  Option<usize> }` (`Copy`, plain data, no logic). `Document` no
  longer has `cursor`/`selection_anchor` fields of its own.
- **Movement** methods (`move_left/right/up/down`, `move_to_line_*`,
  `goto_line`, `move_word_*`, `move_paragraph_*`) take `&mut Cursor`
  instead of mutating `self`: `Document` still computes the new
  position (it reads `self.rope`), it just no longer stores the
  result. This keeps helix-core isolated behind `nas-editor` (ADR
  0001) — nothing about that changes.
- **Editing** methods (`insert_char`, `delete_backward/forward`,
  `delete_region`, `delete_selection`, `replace_all`, `replace_region`)
  take `&mut Cursor`/`&Cursor` and update the cursor passed in exactly
  the way `Document` always has — editing in the window that
  performed the edit is **byte-for-byte identical** to before this
  change (the existing `nas-editor` test suite needed zero expectation
  changes).
- A new pure function, `Cursor::after_change(self, change:
  &TextChange) -> Cursor`, maps a position/anchor through a
  `TextChange` (`from`/`to`/`removed`/`inserted`, already existed,
  used before only to keep syntax highlighting in sync). `nas-term`
  uses this to fix up **every other window**'s cursor on the same
  buffer after an edit — the same problem `Document::pending_changes`
  already solves for incremental highlighting, reused rather than
  reinvented. The documented rule: a position before the edit is
  unaffected; a position at or after the edit's end shifts by
  `inserted.len() - removed.len()`; a position inside the edited
  range — including exactly at its start — collapses to the start of
  the edit. This is deliberately different from the editing window's
  own cursor, which for an insertion at its own position moves *after*
  what it just typed (the direct path above, not `after_change`) —
  that's what "typing" has always felt like.
- `nas-term::Buffer` drops `scroll`/`scroll_left` (now on `Window`,
  below); keeps `document`, `read_only`, `wrap_override` (stays per
  buffer, not per window — nothing in this feature asks for two
  windows on the same buffer wrapping differently, and it keeps things
  simpler), `highlighter`/`highlighted_source`/`highlighter_revision`
  (already independent of any one viewport — `Highlighter::
  highlights(range)` takes the visible range as a parameter on every
  call, no per-screen cache — so N windows on one buffer still cost
  one parse plus N cheap queries, not N parses). It also gains
  `last_cursor`/`last_scroll`/`last_scroll_left`, so a window that
  switches away from a buffer and back resumes exactly where it left
  off.
- A new `nas-term::Window { buffer: BufferId, cursor: nas_editor::
  Cursor, scroll: wrap::ScrollAnchor, scroll_left: usize }` — exactly
  what needs to be "per view" rather than "per document".
- `App` trades `buffers: Vec<Buffer>` + `active: usize` for `buffers:
  Vec<Buffer>` (still the deduplicated-by-path list of open documents)
  plus `windows: Windows` (a registry keyed by a monotonic, never
  recycled `WindowId` — avoids reference invalidation when a window
  closes) + `layout: WindowTree` + `active_window: WindowId`. `modal:
  Machine` stays global — one Insert/Visual/Sequential/Review state,
  not one per window: nothing in this feature asks for a per-window
  mode, and "which window is active" already decides who receives
  keystrokes.

### 2. Layout tree

Always binary — each split separates **one** window into two, the way
Emacs/Vim/Helix all do, never N-ary with a list of weights:

```rust
enum Axis { Horizontal, Vertical } // ratatui's own names (Layout::horizontal/vertical)
enum WindowTree {
    Leaf(WindowId),
    Split { axis: Axis, ratio: f32, first: Box<WindowTree>, second: Box<WindowTree> },
}
```

`ratio` is the first child's share of the split (0.0–1.0, clamped to
`[0.1, 0.9]` so a window never collapses to nothing). Equalizing walks
the *whole* tree and resets every node's `ratio` to 0.5 (not just the
active window's sibling — matches Vim's `Ctrl+w =`). Growing/shrinking
finds the split nearest the active window and adjusts its ratio by a
fixed step (5%), in whichever direction always grows/shrinks the
*active* window, regardless of which child it is.

Window-to-window navigation (`focus_in_direction`) is geometric, not
purely tree-based: it computes each window's actual on-screen `Rect`
(via `WindowTree::leaf_rects`, which lays the tree out with ratatui's
own `Layout::horizontal`/`vertical`) and picks the closest leaf
actually adjacent in the requested direction. A purely tree-based walk
("my parent's other child") gives the wrong answer on an irregular
layout — for example, an L-shape with one tall window on the left and
two stacked windows on the right: tree-adjacency would send "focus
left" from the bottom-right window to the top-right one (its sibling
in the tree), not to the actual window on its left.

### 3. Keys

Navigation (`Alt+j`/`;`/`k`/`l`) was already reserved and documented;
this step only implements it, without changing its meaning. A new
system prefix, `Ctrl+w` ("w"indow — free in `[system]` until now),
follows exactly the mechanism `Ctrl+t` ("tempo") already uses — not a
new mechanism, the same pattern applied to a new prefix:

| Key | Action | Why this letter |
|---|---|---|
| `Ctrl+w ;` | split beside (new window to the right, gets focus) | reuses the directional radical `;` = right, the same one `Alt+;` already uses for "go to the window on the right" — splitting in the direction you then navigate is the same idea, only the access key (Ctrl instead of Alt) changes |
| `Ctrl+w k` | split below (new window below, gets focus) | same idea with `k` = down, mirroring `Alt+k` |
| `Ctrl+w f` | close this window (the buffer stays open, Emacs-style) | free letter; distinct from `Ctrl+k` (close the *buffer*, pre-existing) — closing a window and closing a buffer are different actions and need different keys |
| `Ctrl+w s` | keep only this window | free, mnemonic ("só" = "only") |
| `Ctrl+w i` | equalize every window's size | free, mnemonic ("igualar" = "equalize") |
| `Ctrl+w a` | grow the active window | free, mnemonic ("aumentar" = "grow") |
| `Ctrl+w d` | shrink the active window | free, mnemonic ("diminuir" = "shrink"); doesn't collide with the global "delete" verb (`d` in `[visual]`) because each system prefix is its own closed table — the same already holds for `a` in `[system_prefixes.tempo]` ("autoria"), unrelated to `a` in `[objects.whole]` |

Every action gets a `[commands]` entry (name + description), so all
seven show up in the palette and the direct command line for free
(`/` at the time this was written, `>` after the split-key amendment
below) — the same mechanism any other command already uses
(`docs/keys.md` §5.9), no special-case dispatch code per command.

This does **not** resolve the open decision in `docs/keys.md` §10
about moving `Ctrl+b` to the alternate class — it already anticipated
this exact tension ("the directions are already window directions");
since `Ctrl+w` stays free and the directions stay window-navigation
only, that decision stays open and out of scope for this ADR.

### 4. Screen

`ui::draw`'s root layout generalizes from `[text_area, status_area,
echo_area]` to `[windows_area, echo_area]`: `windows_area` subdivides
recursively per `App.layout` (`WindowTree::leaf_rects`), each leaf
drawing its own gutter/content/status exactly as the single window
did before. The echo area stays global, one, at the very bottom — the
terminal's one real cursor (`place_cursor`) likewise stays on the
active window only.

No 4-sided border around each window (would cost 2 columns and 2 rows
per window). Like Vim/Helix/Emacs: a 1-column-wide vertical line
between side-by-side (`Horizontal`-split) windows; stacked
(`Vertical`-split) windows need no separator of their own, each one's
own status line already separates it from the one below. The active
window is told apart by its status line's *style* — reverse video,
same as today's single-window status line — while every other
window's status line is dimmed; a window's mode label (`[V]`/`[I]`/
...) only shows on the active one, since the modal state is global but
only meaningfully describes the window you're interacting with.

`ui::draw_content` checks the *window's own buffer* (`App::
buffer_read_only_for_window`) to decide whether to diff-render a
window's content, not the global modal state — checking `app.modal.
state() == Review` would wrongly diff-render every window the moment
any one of them had the review buffer open, since the modal state is
shared by all of them.

### 5. Integrations (PR 2 — review beside the code)

`Ctrl+t v`/`Ctrl+t V` open the review in a new window beside the
active one (`App::split_from`, a horizontal split) instead of
swapping the active buffer. If a review window already exists,
opening again just focuses it and loads the (possibly different)
checkpoint into its existing buffer — no second window or buffer. Who
was active at the time (`ReviewSession::origin_window`) and the
review's own window (`ReviewSession::window_id`) are both tracked
explicitly; nothing about review's position or identity is inferred
from `active_window` after that.

**Modal state follows focus.** `ModalState::Review` only holds while
the review window is the active one — `App::set_active_window` (every
assignment to `active_window` goes through it) calls
`sync_modal_for_active_window`, which switches to `Review` on
entering the review window and back to `Visual` on leaving it, the
same transition `Ctrl+t v`/`Esc` already made explicitly. Every
review action (`current_review_hunk`, accept/reject, `h`/`H`
navigation, the live-update rebuild) reads and writes the review
window's own cursor (`ReviewSession::window_id`) directly, never
`active_window` — the two can now differ (the user alt-focused away)
without corrupting either window's state. A consequence: pressing the
review's keys (`Enter`, `u`, `h`/`H`) only does something while the
review window is active; from the code window beside it, the same
keys fall through to `[visual]` as normal.

`g h` sends the hunk under the review window's own cursor to another
window, **without** closing the review or moving focus away from it
— a visual "look over there," not "take me there." The target, in
order of preference: `origin_window`, if it still exists; else the
review window's tree sibling (`WindowTree::sibling` — a leaf found by
walking up to the nearest enclosing `Split` and back down the other
side, so it still finds the right window if that side has been split
further since); else (review ended up as the only window, e.g. via
`Ctrl+w s`) a brand new split is created for it, same mechanism as
opening the review itself.

`Ctrl+o`/`Ctrl+b`/`Ctrl+k` act on `active_window` only, as already
true from PR 1's `set_active_buffer_index` — the one thing PR 2 added
is scoping *when they end review* to match: only when the active
window is the review's own. From the code window beside it, these
leave review running untouched. Ending review this way
(`end_review_session`) does bookkeeping only (log entry, remove the
buffer, fall back any window still on it to the most recently opened
remaining buffer — same fallback `Ctrl+k` always used, cursor/scroll
included) and does **not** collapse the split: that window gets
reused for whatever the action opens next. `Ctrl+q` always ends
review this way regardless of focus. `Esc` (`close_review`) is the
one path that also collapses the split (unless the review window is
the only one left, in which case there's nothing to collapse — the
fallback above already repointed it at another buffer). `Ctrl+w f` on
the review window, or `Ctrl+w s` from a different window, end the
session the same way `Esc` effectively does, each from its own
window-management path, then let their own window-removal logic pick
what's active next; `Ctrl+w s` *from* the review window (keeping it
as the sole window) does not end the session. `Ctrl+w ;`/`Ctrl+w k`
refuse (status message, no-op) while the review window is active — a
second window on the same read-only buffer has nothing to drive it.
- Closing a buffer (`Ctrl+k`) shown in one or more windows: already
  generic since PR 1 (every window pointing at the closed buffer falls
  back to the most recently opened remaining buffer, or a fresh empty
  buffer if none remain) — PR 2 adds an `insta` snapshot as the visual
  confirmation, alongside the logic test PR 1 already had.
- Syntax highlighting and line wrap already respected each window's
  own width for free (both are pure functions of `(text, width)`,
  parametrized per call) — nothing to add for review specifically.

### 6. Performance

Nothing recomputes per window that wasn't already recomputed per
buffer before. `App::sync_highlighters` still iterates `buffers`, not
windows, and is still cheap when there are no `pending_changes`. Line
wrap (`wrap::wrap_line`) is a pure function of `(text, width)` with no
viewport cache — each window calls it with its own width, no extra
cost from there being more than one. Cursor fix-up after an edit
(§1) reuses the same `TextChange` queue already drained to keep
highlighting in sync — not a second pass over the document, just a
`for` loop over the (few) windows on that buffer.

## Architecture

```
crates/nas-term/src/window.rs   # WindowId, BufferId, Window, Axis, Direction, WindowTree, Windows
crates/nas-term/src/app.rs      # App.windows/layout/active_window, split/close/only/equalize/resize/focus
crates/nas-term/src/ui.rs       # per-window gutter/content/status, separators, active-window cursor placement
crates/nas-editor/src/document.rs  # Cursor, after_change, Cursor-taking movement/editing API
crates/nas-keys/keymap/default.toml  # [system] w, [system_prefixes.janela]
crates/nas-keys/src/machine.rs  # SystemAction::*Window*, Action::FocusWindow*, universal_action(Alt+direction)
```

## Out of scope for this ADR

- Everything in §5 beyond the index-shifting fix for closing a shown
  buffer — the review split, live-review-in-a-background-window, and
  `Ctrl+o`/buffer-switch acting on the active window are PR 2.
- Per-window modal state (Insert/Visual/... per window instead of
  global) — no concrete need for it yet.
- N-ary layouts, or any layout besides a binary split tree.
- Resolving `docs/keys.md` §10's open `Ctrl+b` question.

## Definition of done

- `cargo fmt && cargo clippy -- -D warnings && cargo test` green
  across the workspace.
- `nas-editor`: `Cursor`, `Cursor::after_change`, movement/editing
  methods taking a cursor — covered by unit tests, including the
  "cursor exactly at the edit point" case for a non-editing window.
- `nas-keys`: `Ctrl+w` prefix and `Alt+direction` as real actions
  (previously `universal_action` returned `None` for any Alt key) —
  covered by unit tests.
- `nas-term`: `Window`/`WindowTree`/`Windows`, split/close/only/
  equalize/resize/focus, per-window rendering — covered by unit tests
  (the tree itself), end-to-end tests through `App::handle_key`
  (window management, cross-window cursor mapping, buffer-close
  fallback), and `insta` snapshots for 2- and 3-window layouts.
- `docs/keys.md` §5.7 (new `Ctrl+w` table), §5.8 (`Alt+direction` no
  longer "reserved"), §6/§7 (window management no longer listed as
  not implemented) updated.

## Consequences

- `Document` no longer owns a cursor — every caller (today, only
  `nas-term`, plus two trivial AI-tool-surface call sites in
  `nas-commands` that never had a real cursor to begin with) must pass
  one in. This is the right trade for multiple independent views of
  one buffer, but it does make `nas-editor`'s API slightly more
  verbose for the single-cursor case it used to special-case for free.
- A window and a buffer are now different things with different
  lifetimes; code that used to think in terms of "the current buffer"
  has to be explicit about "the current *window*'s buffer" — the
  `_for_window` accessor pattern on `App` makes that explicit at every
  call site that cares.
- Screen rendering cost scales with the number of visible windows
  (gutter/content/status drawn once per leaf) rather than being
  constant — expected and bounded by how many windows actually fit on
  a terminal.

## Amendment (2026-12-12)

Decided by Gabriel: the `Ctrl+w` prefix above is gone, no alias —
every window command it held moves to the Alt class instead. `Ctrl`
is the system class, and window navigation (`Alt+j`/`;`/`k`/`l`)
already lived in Alt before this ADR was even accepted; keeping
split/close/only/equalize/grow/shrink behind a second, separate
prefix was the odd one out, not a deliberate split. Shift intensifies
the same direction radicals navigation already uses — "go past the
edge" (split) instead of moving to the neighboring window (focus) —
so `Alt+Shift+j`/`;`/`k`/`l` replace `Ctrl+w ;`/`Ctrl+w k`, and gain
the two directions the original table never had (`Alt+Shift+j` =
split-left, `Alt+Shift+l` = split-above, alongside the renamed
split-right/split-below). `Ctrl+w f`/`s`/`i`/`a`/`d` move verbatim to
`Alt+f`/`s`/`i`/`a`/`d`.

This also exposed a latent gap in how `nas-term` reads the terminal:
`nas_keys::Key` has no Shift field (Shift is always the letter's own
case, same rule as everywhere else in nas-keys), which costs nothing
on a legacy terminal — it already sends the shifted character itself
for an Alt combo — but the Kitty keyboard protocol with only
`DISAMBIGUATE_ESCAPE_CODES` enabled (no `REPORT_ALTERNATE_KEYS`)
reports the base, unshifted codepoint plus a separate Shift bit
instead. `nas-term::translate_key` now uppercases the character when
both bits are set, closing that gap for `Alt+Shift+<letter>`
specifically (the only combination that goes through it) before it
could ever ship.

Everywhere else in this ADR's original decision and definition of
done — the data model, the window tree, rendering, buffer-close
fallback, review's own split handling — is unchanged by this
amendment; only the access keys and `translate_key` move.

## Amendment (2026-12-12, i3 alignment)

Decided by Gabriel, who uses i3: the window keys now follow i3's own
defaults (`$mod`+`j`/`k`/`l`/`;` to focus — i3 already uses the same
direction letters nas does — `$mod`+`f` for fullscreen,
`$mod+Shift+q` to kill, `$mod+r` for resize mode), with `$mod` mapped
to Alt, which i3 leaves free (its own `$mod` is Super). Concretely:

- `Alt+f` is now `zoom-window` (toggle), not `close-window` — nas's
  equivalent of i3's fullscreen / tmux's zoom: the active window
  fills the content area, and the layout and ratios are kept and
  restored on the next `Alt+f`. A split, a focus move, closing the
  window or opening review while zoomed unzoom first.
- `Alt+Shift+Q` is `close-window` — Shift guards against closing by
  accident, the same reason i3 binds kill to `$mod+Shift+q` rather
  than `$mod+q`.
- `Alt+e` is the new `toggle-split-axis`: flips the split that
  directly contains the active window between side-by-side and
  stacked, i3's `layout toggle split`.
- `Alt+r` enters a persistent resize mode (i3's `mode "resize"`),
  left only via `Esc`/`Enter`. Its own keymap table, `[resize]`,
  binds `j`/`;`/`k`/`l` to move the active window's nearest
  axis-matching border (shrink/grow width, grow/shrink height) and
  `i` to equalize; any other key leaves the mode without running it.
  `grow-window`/`shrink-window` lose their default key (`Alt+a`/
  `Alt+d`) now that resize mode replaces them — they stay real,
  palette-only commands.

Users whose own window manager already claims Alt can rebind any of
this in `[universal]` (and `[resize]`'s own keys, the same way) —
none of it is hardcoded, same as the rest of this ADR's amendment,
above.

## Amendment (2026-12-13, split-key)

Decided by Gabriel, after testing the i3 amendment above: splitting
moves off `Alt+Shift+direction` onto its own prefix, `/` ("divide")
in `[visual]`, with `Alt+/` opening the same prefix in `[universal]`
so it also works from Insert. `Alt+Shift+direction` itself is left
unbound — reserved for a future move-window, as in i3. This is the
one place nas deliberately differs from i3's own defaults (the rest
of the i3 amendment above keeps following them): in i3, `$mod+Shift+
direction` *moves* the focused window; in nas a new window only ever
comes from a split, so there's nothing for that chord to move — using
it for splitting fit nas's own grammar (Shift intensifies a
direction, docs/keys.md rule 3) better than copying i3's chord for a
different action nas doesn't have.

The same move frees `/` from docs/decisions/0014-linha-de-comando-
direta.md's direct command line, which needed a new key of its own —
see that ADR's own split-key amendment. `>` replaces it there.

`docs/keys.md` §5.8 gets the `[prefixes.split]` table and drops the
`Alt+Shift+direction` row; §5.9's command-line key updates to `>`.

## Amendment (2026-12-13, active-window-style)

§4's "every other window's status line is dimmed" (above) is now a
real dark bar — explicit background/foreground, not `Modifier::DIM`,
which read too faintly to tell the active window apart with several
stacked — and the same dimming now also reaches an inactive window's
text, syntax colors and gutter (toward that same background), gated
by `dim_inactive_windows` (default on, docs/config.md); the dark bar
itself stays regardless of that option.

## Amendment (2026-12-14, close-prefix)

Decided by Gabriel after a day of testing: `Alt+q` opens a close
prefix, `[prefixes.close]` (in `[universal]`, like `Alt+/`), that
closes a window other than the active one without moving to it —
`j`/`;`/`k`/`l` for the neighbour that way, or the number every
window shows while the prefix is pending (1–9, left to right, top to
bottom, tmux's `display-panes`). The rules of `close-window` still
hold: never the last window, closing the review window ends the
session, closing unzooms, the buffer stays open. `Alt+Shift+Q` and
`Alt+s` are unchanged. docs/keys.md §5.8 has the table.

## Amendment (2026-12-14, buffers)

Decided by Gabriel: switching buffers leaves the system class for the
alternate class, which settles docs/keys.md §10 (left open in §3
above). Switching only alternates what a window shows; open, save,
reload and close stay Ctrl. `Ctrl+b` is also tmux's default prefix,
so inside tmux it never reached nas.

- `Alt+b` (`previous-buffer`, `[universal]`) goes to the active
  window's previous buffer, and back on a second press, like Vim's
  `Ctrl+^`. This extends §1: each window remembers its own previous
  buffer (`Window::previous_buffer`), alongside its cursors and
  scroll. It points at the buffer's stable `BufferUid`, not its index,
  which shifts when an earlier buffer closes. Closing a buffer sends
  each window that showed it back to that window's previous buffer
  when there is one.
- `Alt+Shift+B` (`switch-buffer`, Shift intensifies) opens the buffer
  list, in the file selector's picker UI: every open buffer, most
  recently used first, fuzzy-filtered, `Tab` completes, `Enter`
  switches the active window, `Esc` cancels. It replaces the inline
  "Switch buffer (a, b, …)" prompt.
- Everything that isn't a file is a special buffer named `*name*`,
  Emacs's convention: `*intro*` (the start screen, now a real
  read-only buffer instead of a view over `[no name]`), `*review*`,
  `*sponsor*`, `*messages*` (message history, which was an overlay).
  They're listed and switched to like any buffer. Switching away from
  the review's own window ends the session, as `Ctrl+o`/`Ctrl+k` from
  it already did (§5).

docs/keys.md §5.8 ("Buffers, Emacs-style") and §5.13 have the details.

## Amendment (2026-12-16, zigen)

Window management leaves the Alt letters for a prefix of its own, `#`,
which looks like a screen cut into panes. `Alt+#` opens it from any
state. This replaces the i3 and close-prefix amendments' keys, not
their rules:

- `# Enter` zoom, `# Q` only this window, `# =` equalize, `# /` flip
  the split's axis, `# q` the close prefix, `# q q` close this window.
  `Alt+f`, `Alt+s`, `Alt+i`, `Alt+e`, `Alt+q` and `Alt+Shift+Q` are
  free.
- `# +` / `# -` (and `Alt++` / `Alt+-`) run `grow-window` and
  `shrink-window`, and re-arm the prefix. **The resize mode (`Alt+r`)
  is gone.** Its `resize-*` commands stay, without a key: they reach
  an outer border on the other axis, which grow and shrink don't.
- The buffer list moves from `Alt+Shift+B` to `* b`, closing a buffer
  has no key any more, and the wrap moves from `Alt+w` to `/ -`.
- `Alt+direction` and `Alt+b` stay.

crates/zigen/SPEC.md §5.8 and §5.15 have the tables.
