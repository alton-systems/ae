# 0026 — Where things open, notifications, and the scratchpad

## Status

Accepted (2026-12-22). It is written to be implemented in three parts:
§2 (where things open), §3 (notifications), §4 (the scratchpad).

All three are implemented, with the changes and details in the
amendments at the end.

## Context

ADR 0015 gave ae windows: an i3-like tree of splits. Three things are
still decided case by case, in Rust:

- **Where a buffer opens.** The review splits the active window to the
  right (`split_from`, `ReviewSession::window_id`), and focuses its
  window if it is already open. Every other buffer ae opens
  (`*messages*`, `*ashilla*`, `*help*`, `*scratch*`, ...) replaces what
  the active window shows (`open_special_buffer`). Nobody can change
  either.
- **What ae says on its own.** `set_status_message` is the only way to
  say anything, so a file that changed on disk takes the same line as
  "Saved.", and the next key erases it. An AI edit to a file you don't
  have open, with no review open, says nothing at all.
- **A window outside the layout.** There is none. A note or
  `*scratch*` costs a split, or the buffer you were in.

## Decision

### 1. What is fixed

- **The base stays the i3 split tree of ADR 0015.** The core gives the
  primitives. Layouts (master and stack, longest-side splitting,
  scrolling columns as in niri) are packages, later. No resize mode
  comes back.
- **The floating-layer rule.** What you pick from and close (the
  palette, files, buffers, checkpoints, every `list-*`) opens in the
  floating box. What you work inside and leave open (code, the review,
  notes, later senlin and `*talk*`) is a buffer in a window.
- **Echo area or notification.** The echo area answers what you just
  did: "Saved.", "Replaced 3 matches.", a command's error. A
  notification is what happened on its own: the AI finished, a
  background test ended, a file changed on disk, a biji alarm, a
  package was updated.

### 2. Where things open

#### Opening is not choosing

Rules apply to a buffer **a command opens**: the review, `*messages*`,
`*scratch*`, `*help*`, a result, a package's buffer. They never apply
to a buffer **you choose** with `* b`, `Alt+b` or `Ctrl+o`: those
change the active window, as today, which is also how one buffer gets
into two windows. Emacs draws the same line between `display-buffer`
and `switch-to-buffer`.

Opening goes through one function, `App::open_buffer`, in this order:

1. **A window on screen already shows the buffer:** bring its text up
   to date and focus it, unless its rule says `focus = false`. No
   second window.
2. **The scratchpad holds it** (§4): show it there.
3. **The first rule that matches** says where it goes.

So that you can also go to a visible buffer yourself, `* b` shows the
window's number in the keys' column of each buffer on screen (`# 2`;
`# 1 # 3` for one in two windows). It is the number `#` shows, so
`# 2` goes there. With a single window there are no numbers.

#### The rules

Rules are data in `config.toml`, an array of tables:

```toml
# ~/.config/ae/config.toml

# The review under the code, instead of beside it.
[[window_rule]]
buffer = "*review*"
open = "below"
size = 40

# The manual in a column of its own, on the right edge.
[[window_rule]]
buffer = "*help*"
open = "side"
edge = "right"
columns = 72

# Whatever a package opens floats, unless a rule above names it.
[[window_rule]]
kind = "package"
open = "float"
width = 70
height = 50
```

| Field | Value | For |
|---|---|---|
| `buffer` | the buffer's name, as shown: `"*review*"` | matching; exactly one of `buffer` and `kind` |
| `kind` | `"review"`, `"output"` (`*messages*`, `*ashilla*`, `*answer*`), `"page"` (`*intro*`, `*help*`, `*sponsor*`), `"scratch"`, `"package"` | matching |
| `open` | `"here"`, `"right"`, `"left"`, `"below"`, `"above"`, `"side"`, `"float"`, `"scratchpad"` | required |
| `size` | 10 to 90, percent of the window it splits; default 50 | `right`, `left`, `below`, `above` |
| `edge` | `"left"` or `"right"` | required by `side` |
| `columns` | 10 to 200; default 40 | `side` |
| `width`, `height` | 20 to 100, percent of the windows' area; default the scratchpad's | `float`, `scratchpad` |
| `share` | a name: rules with the same one use the same window | `right`, `left`, `below`, `above` |
| `focus` | boolean, default `true`: whether opening goes there | all but `here`, `float` and `scratchpad`, which always do |

**The first match wins**, in this order: your rules, in the order you
wrote them; what a package suggests for its own buffers; the built-in
rules; and `here` for the rest. There is no "more specific" rule to
work out: put the exception first.

This is ADR 0007's order, except that the layers are joined instead of
one replacing the other: your list goes in front of the built-in one.
`window_rule` is not allowed in a project's `.ae/config.toml` (ADR 0007
§4: a project never changes how ae behaves).

#### What each place does

- **`here`**: the active window shows it.
- **`right`, `left`, `below`, `above`**: splits the active window. If
  either half would have under 20 columns or 5 rows, it opens `here`
  instead.
- **`side`**: a column on the screen's edge, as tall as the windows'
  area, with a fixed width. It splits no window and isn't in the tree:
  equalizing, flipping and growing tree windows don't touch it. There
  is one per edge; a second buffer for the same edge takes its place.
  If it would leave the tree under 40 columns, it opens as a split on
  that side instead.
- **`float`, `scratchpad`**: §4. Until part 4 ships,
  `--check-config` refuses both with "not available yet".

If the active window is itself a side or floating window, a split
divides the tree window you came from.

#### Closing what a rule opened

A window remembers how a rule used it:

- **The rule created the window:** closing it (`# q q`, or `Esc` in
  the review) removes it, whatever it shows by then, and the layout is
  as it was. Focus goes back to the window you came from.
- **The rule reused a window** (`here`): closing gives back the buffer
  it had, with its cursor and scroll, and the window stays. This works
  in the only window too. A second `# q q` is an ordinary close.

Choosing another buffer in such a window makes it an ordinary window
of yours. A later rule never replaces what you put there. As today,
opening or closing a window ends the zoom.

#### The built-in rules

They live in `crates/ae-config/window-rules.toml`, in the same syntax
and read by the same code as yours:

```toml
[[window_rule]]
buffer = "*review*"
open = "right"
size = 50

[[window_rule]]
buffer = "*messages*"
open = "below"
size = 30
share = "bottom"

# A value or message too long for the echo area.
[[window_rule]]
buffer = "*ashilla*"
open = "below"
size = 30
share = "bottom"
focus = false

# An answer of "?" too long for the echo area.
[[window_rule]]
buffer = "*answer*"
open = "below"
size = 30
share = "bottom"
focus = false

# Part 2: "here", as today. Part 4 changes it to "scratchpad".
[[window_rule]]
buffer = "*scratch*"
open = "here"
```

- **First the review alone**, in a commit of its own that changes no
  behaviour and no snapshot. The rest follow.
- **One bottom window.** `*messages*`, results and answers share it,
  by swapping its buffer. They never add a split each.
- **Results and answers don't take the focus**: you are in the middle
  of evaluating or asking. `Alt+k` goes to the window, `# q k` closes
  it from where you are.
- **An answer is too long** when it takes more than 3 lines of the echo
  area. Today the echo area grows without a limit. A shorter answer
  stays there.
- **`*scratch*` at startup isn't an opening.** With `scratch_at_start`
  it is created in the main window's buffer list, as today, and no rule
  runs. The rule applies when `>scratch` opens it later.

**Future rules**, named and not implemented: `*talk*` in a side column
on the right, and senlin in a side column on the left.

#### Packages

A package opens its buffers through the same function and the same
rules. It may suggest a place in `package.toml`, only for a buffer
named after itself, and your rules win:

```toml
[[window_rule]]
buffer = "*outline*"
open = "side"
edge = "left"
columns = 30
```

Opening needs a new host function, and so **an amendment to ADR 0025**
(its decision 7: growing the language takes an ADR), written with
part 2:

- **`(buffer-open cap name text)`** opens `*name*`, read-only, with
  `text`, or brings it up to date.
- **A new effect, `buffer.open`.** For permission it is ae's
  `write-buffer`, which needs no approval. The capability only reaches
  buffers the same package opened: it can't touch a file's buffer, or
  replace one of ae's.
- The package says **what**, never **where**: the function takes no
  place.

#### Validation

`ae --check-config`, startup and reload share one check, with file,
line and column: an unknown field or value (with a suggestion), both or
neither of `buffer` and `kind`, a missing `open`, a field its `open`
doesn't use, a number out of range, `side` without `edge`, and a
`*review*` or `kind = "review"` sent to `scratchpad` (§4). A rule that
can never match, because an earlier one takes the same buffers, is a
warning.

### 3. Notifications

#### Kinds, and what "seen" means

- **info** leaves by itself after `notification_seconds` (default 5).
- **alarm** stays until seen.

A notification is **seen** when one of these happens:

1. its action's command ran, by any key, from the palette or on `>`;
2. `* >` was opened;
3. it was dismissed.

An info that leaves on its time was not seen: it stays unread in
`* >`. An alarm whose cause is gone is **withdrawn**: it leaves the
screen and is marked read. The agent alarm below uses this, when the
agent goes on.

A notification may name one it replaces (the same file, the same agent
session): it updates that one in place, and its time starts over.

#### On the screen

```
                         ╭ ● claude-code ────────── 14:32 ╮
                         │ 4 files changed, 6 hunks · @ h │
                         ╰━━━━━━━━━━━━━━━━━━─────────────╯
                         ╭ ▲ biji ───────────────── 14:30 ╮
                         │ Call the dentist               │
                         ╰────────────────────────────────╯
                           +2 more · * >
```

- **Where:** the top-right corner, newest on top. The width is 45% of
  the screen, from 30 to 48 columns.
- **Look:** a rounded box. The title line has a mark and the source on
  the left and the time on the right. Then one or two lines of text,
  cut with "…"; the whole text is in `* >`. The action's key is bold.
- **The bottom border drains** as an info's time runs out. An alarm's
  doesn't.
- **Colours:** blue for the AI (`●`), yellow for alarms (`▲`), neutral
  for background work (`·`). They are three new theme scopes,
  `ui.notice.ai`, `ui.notice.alarm` and `ui.notice`, because the
  existing `ui.state.alarm` is the red of destructive commands. The
  yellow is the reserved "needs you" `#F2B705`. Like `ui.state.*`,
  these scopes never warn about reserved colours.
- **At most 3**, and never more than half the height of the windows'
  area. The rest is one line, "+N more · * >". Alarms keep their place
  before infos.
- **No focus, no keys.** The action is shown as a key sequence, read
  from your keymap, and it stays a normal command that works with or
  without the notification.
- **Same floating layer as the lists:** the same box code and theme,
  drawn above them, without dimming what is behind.

**The cursor.** When the cursor is under the stack, the stack **moves**
to the bottom-right corner, above the status line. It goes back when
the cursor is at least two rows clear of the top place. Hiding was
rejected: an alarm would vanish exactly where you are typing, and an
info's time would run out unseen. The half-height limit is what makes
moving always work: the two places never overlap.

**Small terminals.** Under 60 columns or 15 rows, the size at which
lists take the whole screen, there are no boxes. A notification is a
line in the echo area ("claude-code: 4 files changed, 6 hunks · @ h")
with the lowest priority: it shows only while the echo area has nothing
else to say, so it never erases an answer. An alarm's line comes back
until it is seen.

#### `* >`

`message_history` becomes a list of entries with time, source, kind,
text and read or unread. Echo messages are in it too, as source `ae`,
always read. `*messages*` shows the newest first, with a `•` on what
was unread when you opened it:

```
• 14:32  claude-code  info   4 files changed, 6 hunks · @ h
  14:31  ae           echo   Saved.
• 14:30  biji         alarm  Call the dentist
```

#### The AI finished, stopped, or waits for you

`ae hook` hears SessionStart, PreToolUse and PostToolUse, so ae sees
each edit and never the end of a turn. Four events are added, in **an
amendment to ADR 0009** written with part 3:

- **`Stop`** (`ae hook stop`): the turn ended. ae notifies only if the
  turn made edits: "claude-code · 4 files changed, 6 hunks · @ h",
  info, blue. The files are the ones that turn edited; the hunks are
  those in them still to review, so the number is what `@ h` shows.
- **`StopFailure`** (`ae hook stop-failure`): the turn ended on an API
  error. "claude-code stopped: rate limit", alarm, with or without
  edits. The error kind is the event's `error` field, through the
  catalogs; a kind ae doesn't know is shown as it came. The next event
  of the same session withdraws it.
- **`Interrupt`** (`ae hook interrupt`): the turn was interrupted. It
  ends the turn and notifies nothing, since you are there. Its edits
  are not counted in the next turn's notification; they are still in
  the review.
- **`Notification`** (`ae hook notification`), matching
  `permission_prompt`, `idle_prompt`, `elicitation_dialog`,
  `elicitation_url_dialog` and `agent_needs_input`: "claude-code is
  waiting for you", alarm. It has no action, since the answer is given
  in the agent's own terminal (since 2026-12-26 it has one, which goes
  there: ADR 0009's amendment of that day). The next event of the same session
  withdraws it.

The hook appends `{ts, agent, session, event}`, and the error kind for
`StopFailure`, to `agent_events.jsonl` in the project's history
directory. It never keeps the notification's message, the error's
details or the agent's text. ae checks the file by `stat` on the idle tick, as it
does the journal, and reads only what came after it started.
`session-start` drops events older than a day.

`ae hooks install`, `uninstall` and `status` cover all seven events:
SessionStart, PreToolUse, PostToolUse, Stop, StopFailure, Interrupt and
Notification. Installing over the older three adds the missing four.

What Claude Code's
[hooks reference](https://code.claude.com/docs/en/hooks) says about
these events (read on 2026-12-22):

- **A turn ends with one of three events.** `Stop` doesn't run after an
  interrupt or an API error; `Interrupt` and `StopFailure` do ("Stop",
  "StopFailure", "Interrupt"). Edits of a turn that ended in
  `StopFailure` are counted in the next turn's notification.
- **`Interrupt` needs Claude Code 2.1.335 or later**, and doesn't run
  while Claude Code is exiting, or when `Ctrl+Enter` sends queued
  messages ("Interrupt"). Without it, an interrupted turn's edits are
  counted in the next turn's notification.
- **The waiting alarm is late by design.** `permission_prompt` "fires
  once you haven't typed for about six seconds", and `idle_prompt`
  "about 60 seconds after Claude finishes responding", only if you
  haven't typed since ("Notification", the note under the table of
  matchers).

**If the new events aren't installed** but the older ones are:

- Without `Stop`, ae notifies after **30 seconds with no new edit** by that session. A
  long pause between edits then gives two notifications.
- If any of the four is missing, ae says so once per project, through
  `told.json`: "ae can tell when claude-code finishes, stops or waits
  for you: run ae hooks install". It finds out by reading the same settings `ae hooks status` reads.

#### Do not disturb

- **`do-not-disturb`** toggles it, from the palette or on `>`. It has
  a built-in alias, **`dnd`**: the first entry of `[aliases]` in
  zigen's `default.toml`, empty until now. The palette shows both, as
  it does with any alias.
- **`>dnd 30m`** turns it on for that long (`90s`, `2h`, `1h30m`), and
  again sets a new end. It lasts for the session and isn't saved. The
  argument is a new `ArgKind::Duration`, optional: `>dnd` alone runs at
  once.
- While it is on, nothing pops up, in ae or on the desktop. Everything
  goes to `* >`, unread.
- **The active window's status line shows `◐`**, with the number of
  alarms held: `◐ 2`.
- When it ends, by hand or on its time, the alarms not seen yet show.
  Infos that passed are not replayed.
- **`notification_allow`** lists the sources that get through anyway.
  It is empty by default.

#### The desktop

When the terminal is out of focus, a notification also goes to the
desktop.

- **Focus.** ae already asks for focus events (`CSI ? 1004 h`) and
  handles `FocusGained`; part 3 handles `FocusLost` too. Until the
  first event, ae takes itself as focused. An info's time doesn't run
  while the terminal is out of focus, so it is still there when you
  come back.
- **Protocol.** Kitty's OSC 99, with title and body in base64, the
  application name `ae`, and an id for each notification. Urgency is
  normal for info and critical for alarm. Clicking focuses the
  terminal's window, which is Kitty's default. When a notification is
  seen in ae, `p=close` closes it on the desktop.
- **Only in Kitty.** `desktop_notifications = "auto"` sends if
  `KITTY_WINDOW_ID` is set. Inside tmux that variable comes from where
  the tmux server started, so it can be wrong after attaching from
  another terminal; `"on"` and `"off"` settle it. ae doesn't query the
  terminal: the answer would arrive among the keys, and crossterm
  doesn't read it.
- **Inside tmux** (`TMUX` set), the sequence goes in tmux's DCS
  passthrough: `ESC P tmux;`, the sequence with every `ESC` doubled,
  `ESC \`.

The documentation will ask for this in `tmux.conf`:

```tmux
set -g allow-passthrough on
set -g focus-events on     # then detach and attach again
```

With `on`, tmux passes the sequence only while ae's pane is visible. If
ae is in a tmux window you aren't looking at, tmux drops it, and ae
can't tell. `set -g allow-passthrough all` covers that case, and lets
any program in a hidden pane do the same. The documentation will say
both.

`App` doesn't write to the terminal: it leaves the notification in
`pending_desktop`, and `main.rs` sends it, as with
`pending_clipboard_write`.

#### The event loop

Today the 3-second `poll` timeout is also the clock of the periodic
checks. Draining a border needs shorter waits (one column at a time,
about 100 ms), which would run those checks 30 times as often. So the
checks get a deadline of their own, and `poll` waits for whichever
comes first. With nothing on screen, ae wakes as often as today.

#### The audit

`app.rs` calls `set_status_message` in about a hundred places. These
are the ones that aren't a direct answer to a key, and the ones that
look like it and aren't:

| What | Where | Becomes | Why |
|---|---|---|---|
| A file changed on disk and was reloaded | `check_external_changes` (idle tick, focus) | info, source `disk` | Nobody asked. If the last save was the AI's, it is left out: the agent's notification covers it |
| A file changed on disk, and you have unsaved edits | the same | alarm, action `reload-buffer` | You must decide, and today the next key erases it |
| A file changed on disk and couldn't be reloaded | the same | alarm | The buffer no longer matches the file |
| The same three, found when opening, switching or closing a buffer | `check_external_change_active` | the same notifications | You asked for the buffer, not about the disk |
| The same, found by `Ctrl+s` | `save` | echo area: the "overwrite?" question alone | The question already says it, and it answers the key |
| "review updated: +1 hunk" | `check_review_live_update` | info, source `review`, one that updates in place; dropped when the agent's turn ends | It happens on the idle tick, once per edit |
| AI edits with no review open | nothing today | the agent's notification | The case notifications exist for |
| The start screen's pending hunks | `refresh_start_screen` | stays in `*intro*` | It is part of a page, not a message |
| Configuration refused at startup | `show_startup_message` | alarm, source `config` | ae runs on other settings than yours |
| Emergency keys in use | the same | alarm, source `keys` | The same, for the keys |
| Configuration and catalog warnings, the rename from nas | the same | info, one each, instead of one line joined by " · " | They happened at startup, and today they cut each other off |
| `init.ashl` failed on first use | `ensure_init_loaded` | alarm, source `init.ashl` | You opened the palette, not `init.ashl` |
| Configuration or `init.ashl` reloaded, or refused, on save | `save`, `reload_config_if_relevant` | stays in the echo area | It answers your `Ctrl+s`. ae reloads at no other time |
| The Ashilla watchdog, or a VM bug, in `>(`, `,` or a command | `show_ashilla_outcome` | stays in the echo area | The code ran because of your key. Nothing in Ashilla runs in the background yet; when it does, a notification |

Two messages set `status_message` directly and never reach `* >`: "need
two checkpoints" (`checkpoint_diff`) and the wrong confirmation word
(`confirm_delete_history`). They are answers, so they stay in the echo
area; part 3 sends them through `set_status_message`.

Sources with no code yet, for later: background tests, biji, package
updates.

### 4. The scratchpad

#### A window outside the tree

A floating window is a real `Window`: its own cursors, scroll and
editing. It is drawn over the tree, centred, in a rounded box with the
buffer's name on top and its own status line. The default size is
`scratchpad_width` and `scratchpad_height`, both 60 (percent). Under 60
columns or 15 rows it takes the whole windows' area.

There are two kinds:

- **`float`** (by a rule): on screen until you close it.
- **scratchpad**: it can also be hidden. Each buffer there keeps its
  own window while hidden, so its cursors and scroll stay as they were.
  The buffer stays open and is listed in `* b`, with `# s` in the
  keys' column.

#### Show, hide, send, bring back

As in i3's `scratchpad show` and `move scratchpad`:

- **Show and hide, one key (`# s`).** Hidden: it shows. Showing, with
  the focus elsewhere: it takes the focus. Showing, with the focus: it
  hides, and focus goes back to the window you came from. With several
  buffers, the one just hidden goes to the end of the line, so the next
  press shows the next one. One at a time is on screen. `* #` lists
  them all, and `Enter` there shows that one.
- **Send (`# S`)**: the active window's buffer goes to the scratchpad,
  hidden, with its cursors and scroll. The window stays and shows its
  previous buffer. The echo area says which key shows it.
- **Bring back (`# ! S`)**: the scratchpad's buffer goes to the window
  you came from, and leaves the scratchpad.

#### With everything else

**Mode and focus.** The modal state stays global (ADR 0015 §1).
Entering a floating window changes the mode only as any change of focus
does. The scratchpad stays on screen when the focus leaves it, dimmed
as an inactive window, as in i3: a note beside the code. It can cover
the cursor of the window under it; `# s` twice puts it away.

**Directions.** `#` alone has no directions in the keymap. The keys
that take one do this while a floating window has the focus:

| Keys | From a floating window |
|---|---|
| `Alt+j` `;` `k` `l` | goes to the nearest tree or side window that way, measured from the box's centre; with none that way, back to the window you came from. So a direction always leaves it. It isn't hidden |
| `# q j` `;` `k` `l` | closes the window that way, by the same measure; with none, "No window there." |
| `/ j` `;` `k` `l`, `# /` | refused, with a message: it isn't in the layout |
| `# 1`–`# 9`, `# q 1`–`9` | floating windows on screen are numbered after the others |
| `# Enter` | zooms it, as any window |
| `# +`, `# -` | its width and height, 5 points each |
| `# =` | equalizes the tree, as always |
| `# q !` | refused, with a message |

From a tree window, a direction never goes to a floating window: `# s`
or its number does. `# q !` there closes the other tree and side
windows and every `float`, and hides the scratchpad without emptying
it.

**The review** can't go to the scratchpad: closing its window ends the
session, and hiding would leave that undecided. `# S` on it is refused,
as splitting it is, and so is such a rule. `float` is allowed. `g h`
from a floating review goes to the window the review was opened from,
or to the first tree window.

**Closing.** `# q q` in a scratchpad window takes the buffer out of the
scratchpad; it stays open. Closing the buffer (`>close-buffer`, `Del`
in `* b`) removes its scratchpad window too, instead of giving that
window another buffer. The last tree window still can't be closed,
whatever floats over it.

**Lists** open over the scratchpad and take the keys, as over any
window. What you choose acts on the active window: `* b` and `Enter`
changes the buffer of the floating window you are in.

**Rules.** `open = "scratchpad"` sends the buffer there and shows it.
Part 4 changes `*scratch*`'s built-in rule to this.

**Uses:** a note and `*scratch*` now; `*talk*` and the ishell
visualizer later.

**Drawing order:** tree and side windows, then floating windows, then
lists, then notifications.

## Keys

Checked against `default.toml`: in `[prefixes.windows]`, `s` and `S`
are free; in `[prefixes.windows-not]` only `q` is taken; in
`[prefixes.opposite]`, only `u` and `U`. The alternatives are
kept for the record:

| Keys | Command | Why | Alternative |
|---|---|---|---|
| `# s` | `scratchpad-show` | **s**cratchpad, one key after `#`, used all the time | `# _`: a window put down to a line, like a minimize button. Free, and close to i3's `$mod+minus`, but one more symbol to learn |
| `# S` | `scratchpad-send` | Shift takes `s` further: not a look at the scratchpad, but into it. i3 also adds Shift to the same key | `# s` as a prefix, with `# s s` for "this one" (doubled is "this"). It costs the frequent key a third press |
| `# ! S` | `scratchpad-return` | `!` before an action is its opposite: not send | `# ! s`, shorter, but the opposite of a toggle is itself |
| `! >` | `dismiss-notifications` | `>` is the area of messages, as in `* >`; not messages: put them away | `# q >`: close, messages. It also works from Insert (`Alt+# q >`), with one more key |
| none | `do-not-disturb`, alias `dnd` | rare; palette, `>do-not-disturb` and `>dnd` | — |

- **`s` already means "select"** (and "save" with Ctrl).
  `radicals.toml` gets two entries limited to `windows` and
  `windows-not`, "scratchpad" and "into the scratchpad", as `-` is
  "less" there.
- `Alt+# s` works from Insert, with no new entry. `* .` and `Space t`
  stay reserved.
- **Every command is in the palette and on `>`.** The old `[commands]`
  table is gone (ADR 0016 §2), so each command gets a
  `command-desc-<name>` in both catalogs (`command-desc-do-not-disturb`;
  an alias has none), an entry in `groups.toml`
  (windows for the scratchpad, system for the rest) and a declared
  effect, `pure`.

Each part changes `crates/zigen/SPEC.md` first, then the keymap.

## Options

| Option | Values | Default | Part |
|---|---|---|---|
| `[[window_rule]]` | §2 | the built-in rules | 2 |
| `notification_seconds` | 1 to 60 | 5 | 3 |
| `notification_allow` | list of sources | `[]` | 3 |
| `desktop_notifications` | `"auto"`, `"on"`, `"off"` | `"auto"` | 3 |
| `scratchpad_width`, `scratchpad_height` | 20 to 100 (percent) | 60 | 4 |

None is allowed in a project's `.ae/config.toml`. In TOML, plain
options must come before the first `[[window_rule]]`.

## Data model

`window.rs`:

```rust
pub struct Window {
    // ... as today, plus:
    /// How a rule used this window; None once you choose its buffer.
    pub placed: Option<Placed>,
}

pub struct Placed {
    /// The rule's `share`, to find the window again.
    pub share: Option<String>,
    /// Where focus goes when it closes.
    pub origin: WindowId,
    pub how: Placement,
}

pub enum Placement {
    /// Closing removes the window.
    Created,
    /// Closing gives this buffer back.
    Reused(BufferUid),
}

/// Where every window is. Replaces `App::layout`.
pub struct Arrangement {
    pub tree: WindowTree,              // never empty, as today
    pub left: Option<SideWindow>,      // part 2
    pub right: Option<SideWindow>,     // part 2
    pub floating: Vec<Floating>,       // part 4; last is on top
}

pub struct SideWindow { pub window: WindowId, pub columns: u16 }

pub struct Floating {
    pub window: WindowId,
    pub width: u8,                     // percent
    pub height: u8,
    pub origin: WindowId,
    pub kind: FloatKind,
}

pub enum FloatKind {
    Rule,
    Scratchpad { shown: bool },
}
```

- **`WindowTree`** keeps its shape. `split` takes the new window's
  share instead of always 50/50. `focus_in_direction` moves to
  `Arrangement`, over the rectangles of every tiled window, sides
  included; `leaf_rects` still gives the tree's.
- **`Arrangement`** answers what is on screen and where:
  `tiled_rects(area)`, `floating_rects(area)`, and `visible_rects(area)`
  for both, which the window numbers use.
- **`Windows`** still holds every window, hidden ones included. So the
  loops that follow an edit or fix a buffer's index
  (`propagate_changes`, `clamp_windows_on_buffer`,
  `end_review_session`) reach hidden windows with no change.

`App`:

- `layout` becomes `arrangement`. `active_window` may be any window on
  screen, and never a hidden one.
- **`windows.len()` stops meaning "windows in the layout"**:
  `close_window_by_id`, `close_review` and `ui`'s labels use it that way
  and must ask the arrangement.
- `open_buffer` replaces the body of `open_special_buffer` and the
  split in `open_review`. `ReviewSession` keeps `window_id` and
  `origin_window`, now filled in from what `open_buffer` did.
- `review_goto` splits the review's window when it has no sibling. A
  side or floating window isn't in the tree, and the split would
  silently do nothing: it uses the first tree window instead.
- `close_buffer_at` gives every window of a closed buffer another one;
  for a scratchpad window it removes the window.
- `Buffer` gets a `kind`, and `special` stops being `&'static str`,
  since a package names its buffer at run time.
- `message_history` becomes `Vec<Message>`, and `notices: Notices`
  holds what is on screen, do not disturb, and terminal focus. It is a
  module of its own, `notices.rs`, with "now" as a parameter, so tests
  don't sleep.

`ui::draw`:

1. Lay out: the echo area, then the sides, then the tree in what is
   left.
2. Draw tree and side windows, with separators, or the zoomed one.
3. Draw floating windows, bottom to top: clear, box, and the same
   `draw_window(id, rect)` as any window, taken out of today's loop.
4. Draw the echo area and, if one is open, the list. Today an open list
   returns from `draw` early; it no longer can.
5. Place the terminal's cursor: list, prompt or active window.
6. Draw notifications, last, knowing the cursor's cell.

## Test plan

**Part 2**

- Rules: each field, each error with line and column, the order (yours,
  package, built-in), and the built-in file through the same parser.
- The review's existing tests and snapshots pass unchanged in the
  commit that moves it to the rules.
- Opening: a visible buffer is focused, not duplicated; `* b`, `Alt+b`
  and `Ctrl+o` never run a rule; `*messages*` and then `*ashilla*` use
  one window.
- Closing: a created window restores the same tree and ratios; a reused
  one gives back buffer, cursor and scroll; a buffer you chose is never
  replaced.
- Snapshots: a side column, alone and beside splits; the bottom window;
  the fallback when there is no room; numbers in `* b`.
- `buffer-open`: refused without the effect, and refused for a file's
  buffer, one of ae's or another package's.
- By hand: change the review's rule, save, open the review.

**Part 3**

- `notices.rs`, with a given "now": expiry, stacking, "+N more",
  replacing in place, each way of being seen, withdrawal, the pause out
  of focus, `do-not-disturb` with a duration, held alarms, `notification_allow`.
- Every row of the audit: what it becomes, and that `Ctrl+s` still
  answers in the echo area.
- A notification changes no key: the same keys give the same result
  with and without one on screen.
- Snapshots: each kind, three and more, the cursor under the stack, a
  small terminal, over a list, `◐ 2`.
- Desktop: the exact bytes, plain and inside tmux; nothing while
  focused, under do-not-disturb, or outside Kitty.
- `>dnd`, `>dnd 30m` and `>do-not-disturb 30m` do the same thing, and
  your `[aliases]` keep the built-in one.
- Hooks: `stop` with and without edits; `stop-failure` with a known
  and an unknown error kind, and withdrawn by the session's next event
  but not by another session's; `interrupt` notifies nothing, and the
  next `stop` counts only its own turn's edits; after `stop-failure`,
  the next `stop` counts both turns'; `notification` by type.
- Install, uninstall and status with seven events, and install over
  the older three. The 30-second fallback, and the message told once.
- `agent_events.jsonl` never holds a message or an error's details.
- The loop: periodic checks keep their interval while a border drains.
- By hand, in Kitty and tmux on i3: another workspace, another tmux
  window with `on` and with `all`, a real Claude Code turn.

**Part 4**

- Show, hide, cycle, send and bring back, with one and several buffers;
  cursors and scroll survive hiding, and an edit from another window
  while hidden.
- Each row of the directions table, from a floating window and over
  one, two and L-shaped layouts.
- The review refused in the scratchpad, and `g h` from a floating one.
- Closing the buffer, the window, and the last tree window under a
  float.
- `*scratch*` at startup and through `>scratch`.
- Snapshots: over splits, inactive, zoomed, on a small terminal, under
  a list, under a notification.
- By hand: a note open while coding, for a day.

## Out of scope

Next, in ADRs or amendments of their own:

- a stacked or tabbed container;
- saving and restoring the tree (sessions, "]");
- `back_and_forth` to the previous window;
- workspaces with `Alt+1` to `Alt+9`.

Also out: layouts as packages, moving or freely placing a floating
window, notifications sent by packages, desktop notifications outside
Kitty, and reopening a closed window (`# ! q`, still reserved).

## Consequences

- One function decides where a buffer opens, and a feature no longer
  splits windows itself.
- `# q q` closes a window or gives back a buffer, depending on how the
  window came to show it. That is the price of a layout that comes back
  by itself.
- `* >` becomes a record of what happened, not only of what the echo
  area said.
- ae depends on four more events of Claude Code. Without them it works,
  and guesses when a turn ended.
- "On screen", "in the layout" and "open" are now three different
  things for a window, and code has to say which one it means.

## Amendment (2026-12-23, decided while implementing §3)

- **`SessionEnd` is installed too**, so `ae hooks` covers eight events,
  not seven. It records when a session ends, for pruning
  (docs/decisions/0005-historico-com-autoria.md, amendment of the same
  date).
- **An interruption isn't always silent.** The event says who made it.
  When it was you, ae says nothing, as §3 has it; when it was another
  session or a hook, an info says "claude-code was stopped by another
  session" or "by a hook"
  (docs/decisions/0009-integracao-por-observacao.md, amendment of the
  same date).
- **A window a rule reused remembers where it was** (§2, "Closing what a
  rule opened"): its cursors and scroll from the moment the rule took
  it, following the text as it is edited. Before, it came back at the
  buffer's last position, which could be another window's.

## Amendment (2026-12-23, details settled while implementing §4)

What §4 left open, and how it was filled in:

- **What you send is the next to show.** `# S` says that `# s` shows the
  buffer, so it goes to the front of the line; what `# s` hides goes to
  the end.
- **`# S` from a floating window** sends the window itself, with its
  size, and focus goes back to the window you came from.
- **`# ! S` with nothing on screen** brings back the next in the line,
  to the active window.
- **"That way" from a floating window** is where each window's own
  centre is from the box's. The box's centre usually falls inside some
  window, and that one can still be the one on the left. A window
  centred along with the box is no way at all.
- **Numbers.** Floating windows are numbered oldest first, not by which
  is on top, so a number doesn't change hands with the focus. A window
  partly under the box has its number in the largest part that shows,
  since the centre of a lone window is always covered.
- **The terminal's cursor** isn't drawn over a box that covers it.
- **A rule that reused the scratchpad's window** (`here`) still gives the
  buffer back when the page closes, by `# q q` or `>close-buffer`; the
  window goes only with its own buffer.
- **The review with `open = "here"`**, opened from the scratchpad, opens
  in the split you came from.

## Amendment (2026-12-23, closing a page opened over the scratchpad)

One window of the scratchpad shows at a time, so a page that opens there
hides the one on screen. **Closing the page shows that one again**, as a
reused window gets its buffer back (§2, "Closing what a rule opened"),
and focus goes to it if it had the focus then. Only while the page is
still the one that took its place: once you hide the page, send it, or
choose another buffer for its window, closing brings nothing back.

## Amendment (2026-12-23, fossa's colours)

[ADR 0027](0027-fossa.md) changes the colours of §3: an agent's
notification is in the agent's amber, its alarms too; an alarm that isn't
the AI's is violet (`attention`); one because something went wrong is red
(`ui.notice.error`).

## Amendment (2026-12-25, fossa's stage 5)

[ADR 0027](0027-fossa.md) changes how a notification of §3 looks: a square
box whose lines have the source's colour, the key or a time in the right
corner, and the texts "finished · ● 6 hunks" and "asks for permission". The
rest of §3 stands.
