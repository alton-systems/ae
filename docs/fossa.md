# fossa in ae

fossa is the design system of the ishell family
([ADR 0027](decisions/0027-fossa.md)). This is the reference for ae: what
each colour means, its value in the palette, and where ae uses
it. The values are in `crates/ae-config/src/fossa.rs`; the theme that
gives each `ui.*` scope its role is in `crates/ae-config/src/theme.rs`.

**The roles are fixed. A theme changes only their values.**

## Roles

Contrast is WCAG 2's ratio against `bg` and against `panel`. Text needs
4.5 on both, and the tests compute it.

| Role | Value | On `bg` | On `panel` | Where |
|---|---|---|---|---|
| `bg` | `#0a0f14` | – | 1.04 | Reference only. Ink on `selected` and on a secondary cursor |
| `panel` | `#0f1419` | 1.04 | – | Boxes: lists, notifications, floating windows (`ui.list`); an inactive modeline |
| `chip` | `#1a2229` | 1.20 | 1.15 | The background of the modeline's segments (`ui.modeline.chip`). Never under `dim` (3.96) nor `error` (4.28) |
| `line` | `#26323c` | 1.47 | 1.41 | An idle border, the time a notification has spent, and the lines inside a list (`ui.list.border`); the text behind an open list (`ui.backdrop`); faint, behind the cursor's line (`ui.cursor.line`) |
| `fg` | `#d6e4ea` | 14.79 | 14.23 | Text (`text`, `ui.list`), titles and keys (`ui.list.title`, `ui.list.key`), the cursor line's number (`ui.margin.current`) |
| `muted` | `#8a9ba6` | 6.71 | 6.45 | The name on a notification of background work (`ui.notice`), an external author (`ui.author.external`), what a key does and other labels (`ui.label`), punctuation |
| `dim` | `#71808b` | 4.73 | 4.55 | Line numbers and an external change's bar (`ui.margin`), metadata in lists (`ui.list.dim`), an inactive modeline's text (`ui.modeline.inactive`) |
| `accent` | `#2dd4bf` | 10.34 | 9.94 | The cursor (`ui.cursor`, `ui.cursor.secondary`), you (`ui.author.you`), the mode's block (`ui.modeline.mode`), an open list's bar and the lines around it (`ui.list.bar`, `ui.list.frame`) |
| `teal-dark` | `#1e8a9a` | 4.73 | 4.55 | The logo's gradient |
| `selected` | `#f5c26b` | 11.74 | 11.29 | The background of the chosen list item, only (`ui.list.selected`) |
| `agent` | `#d49a4a` | 7.81 | 7.51 | What an AI agent wrote or says (`ui.author.agent`, `ui.diff.ai`, `ui.notice.ai`, `ui.state.ai`), and the block of one that asks (`ui.modeline.agent`) |
| `other` | `#6ea8ff` | 7.98 | 7.68 | Another person (`ui.author.other`) |
| `live` | `#86efac` | 13.70 | 13.18 | Added, accepted, ok (`ui.diff.added`, `ui.replace.new`, `ui.state.ok`) |
| `error` | `#ef4444` | 5.11 | 4.92 | An error, a denial, something removed or destructive (`ui.state.error`, `ui.notice.error`, `ui.diff.removed`), and the block of an agent that stopped (`ui.modeline.error`) |
| `attention` | `#a78bfa` | 7.07 | 6.80 | Needs you and isn't the AI: an alarm, a search with no match (`ui.notice.alarm`, `ui.state.attention`) |
| `region` | `#23384a` | 1.59 | 1.53 | The background of marked text (`ui.selection`) |
| `match` | `#134e4a` | 2.03 | 1.95 | The background of the current search result (`ui.replace.current`) |

What is drawn on `chip` has its own test: `fg` 12.37, `live` 11.46,
`accent` 8.65, `other` 6.67, `agent` 6.53, `attention` 5.91, `muted` 5.61.
Dark ink (`bg`) is 10.34 on an `accent` block, 7.81 on `agent`, 5.11 on
`error`.

The logo (`teal-dark`) comes in stage 6, and nothing tells another person
apart yet, so `other` has a scope and no use.

A secondary selection is a darker region, `#192a38`: the one interface
colour that isn't a role's own value.

## Palette strip

Wherever the palette is shown as a strip, in this order:

`panel` `line` `muted` `fg` `accent` `teal-dark` `agent` `other` `live`
`attention` `selected`

## Rules

- **Shape says the state, colour says who.** `●` always means "to
  review", in its author's colour: hunks, and never that an agent works
  or waits.
- **The author is shown in four ways:** you in `accent`, an agent in
  `agent`, another person in `other`, and external in `muted`, dashed
  where there is a bar (the margin's `┆`). A plugin's edit
  counts as external.
- **Honest about what it knows:** what is only partly an agent's, or
  whose author isn't known, is external.
- **On the yellow of `selected`, everything is in dark ink** (`bg`): a
  `●`, a key, a number. A matched letter there is told by its weight.
- **`selected` is the background of a list's chosen item**, and nothing
  else.
- **`attention` needs you and isn't the AI.** An agent that waits for you
  is in `agent`; anything that went wrong is in `error`, whoever did it.
- **Colours that appear together also differ in lightness**, so they
  don't rely on hue alone. `agent` against `error` is 1.53:1 (the tests
  ask for 1.4).
- **ae doesn't paint the background.** It keeps the terminal's; `bg` is
  only a reference, for contrast and for what is dimmed toward it. Boxes
  do have one, `panel`.

- **What is said once isn't said again.** The modeline and the echo line
  leave out what the buffer in their window already shows. Each buffer
  declares what that is (`Segment`, in `crates/ae/src/app.rs`): `*review*`
  and `*intro*` show the hunks to review, and `*config*` its files' error.
  Other windows don't count. Nor does the echo line say what a
  notification on the screen does.

## The margin

Three columns at the left of a file's text:

| Column | Shows |
|---|---|
| marker | `●` on every line of a hunk to review, in its author's colour. One mark to a line: `●` to review, then `◆` a note, then `E` a diagnostic. Only `●` exists yet |
| number | the line's, in `dim`; the cursor's line in `fg`, bold. `line_numbers = false` hides only this column |
| change | the line against the last commit: `▌` added or changed, in its author's colour; `┆` in `dim` (`muted` on the cursor's line), the same by someone external or unknown; `▔` on the line after something deleted. Nothing: as in the last commit |

- **A hunk to review** is what `@ h` would show and you haven't accepted,
  unless it is only yours.
- **A changed line's author** is whoever wrote what is new in it. Who
  wrote the part that is already committed doesn't count.
- A line both changed and with something deleted before it shows the
  change. After the last line, the deletion is on the last one.
- A file the last commit doesn't have is all new. With no repository, or
  no commit, the column is empty.
- What isn't a file (`*scratch*`, `*help*`) has only line numbers.
- The cursor's line, in the active window, has a faint background, and
  nothing else.

**Without colours** (`NO_COLOR`, a terminal that has none, or a theme that
gives you, an agent and another person the same colour, like console) the
character says who: `|` you, `:` an agent, `.` external, `/` another
person, and `*` for to review. `▔` stays, and doesn't say who.

### Several authors

There are two rules, because the two places answer different questions:

- **In the margin and the review**, a hunk (or a line) by several authors
  has the colour of the one that most needs a review: agent, then
  external, then another person, then you. The question is "do I have to
  look at this?".
- **On the start screen**, a file by several authors keeps a `muted` `●`.
  The question is "whose is this?", and it is no one's alone.

## The line's label

At the right end of the cursor's line: `◆ claude-code · session a1b2 ·
4 min ago · ● not reviewed`. The name and the `●` part are in the author's
colour, the rest in `muted`. It has no key.

- `◆` means an agent. Nobody else has it here, in the review, in a
  checkpoint's preview or in the authorship list: unknown or external
  authorship is only the words, in `muted`.
- Only in the active window, only when the line isn't as in the last
  commit, and only when who changed it isn't you.
- `● not reviewed` only while the line is in a hunk to review.
- What isn't known (the session, the time) is left out.
- It needs two free columns after the text and the cursor. With less it
  isn't shown at all, never cut.

## The review

`@ h` has a line about the session (its first letters, from when to when,
the agent) and two boxes, side by side from 80 columns on, one above the
other under that:

- **The hunks**, one to a line: `●` to review, `✓` accepted (`live`), `✗`
  rejected (`error`), then `file:line`, what is known about it, and how
  many lines came and went. Only a replace and other grouped edits have a
  description; ae makes none up. The selected one is dark ink on
  `selected`; hunks decided together are selected together.
- **The selected hunk**, with three lines around it. A removed line has a
  faint `error` background, an added one its author's.

The keys are on one line, the key in bold and what it does in `muted`. The
last ones go when there is no room; how to go to the hunk and the way out
always stay.

## The modeline

The line under each window, on `panel`. In the active one, from the left:

| Part | Shows |
|---|---|
| mode | A block, dark ink on `accent`, bold: VISUAL, INSERT, REVIEW or SEQ, in the interface's language |
| branch | On a chip, in `muted`, only off the default branch: what `refs/remotes/origin/HEAD` points to, or else `main` or `master`. With a detached HEAD, the commit's short hash. Outside a repository, nothing. It comes from the files in `.git`; no `git` runs |
| name | The file's, in bold `fg`, and a `+` in `accent` when it isn't saved |
| agents | Each with a session open in the project; see the next table |
| `● 3` | Except in the review and the start screen, which show them, the hunks to review in the project, in the colour of the author that most needs it: agent, external, other. The same hunks the margin marks, so not the ones that are only yours |
| `dnd`, `dnd 2` | Do not disturb, in `attention`, and how many alarms it holds |
| `zoom · 3 sel` | A zoomed window, and more than one selection, in `muted` |
| `41:9` | The position, in `muted`, with no chip |

What is on the right before the position shares one chip, which isn't
there with nothing to say.

| An agent | Is drawn |
|---|---|
| idle | its name, in `muted` |
| at work | the spinner and its name, in `agent` |
| asks for permission | a block, dark ink on `agent`: `claude-code asks` |
| stopped on an error | a block, dark ink on `error`: `claude-code stopped` |

What ae can tell of an agent, and what it can't, is in
[observacao.md](observacao.md#what-the-modeline-knows-of-an-agent). The
muted name says only that a session is open. After a block, the rest goes
on the line itself: the `●` is never inside one.

**The spinner** is a braille frame every 120 ms, only while an agent works.
It stands still, as `⣿`, while the terminal is out of focus or with
`spinner = false`.

**The arrows** at the ends of the blocks are Powerline's glyphs
(`modeline_arrow`, [config.md](config.md)). Without them the blocks are
the same, with straight edges.

**A narrow window** drops, in this order: the branch, the agents' names
(the spinner and the blocks' words stay), and the mode's word for its first
letter. If that isn't enough, `dnd`, `zoom` and `sel`, then the agents. The
mode, the file, the `●` and the position stay; the name keeps its end,
after a `…`. Nothing is drawn past the window's width.

**An inactive window** has the name and the position in `dim`, and its own
file's `●`, in the author's colour with the DIM modifier. A `+` says that
it isn't saved, in `dim` too.

**Without colours** the active line is reversed as a whole, the mode is
`[VISUAL]`, there are no arrows, and `*` is the `●`. With `NO_COLOR` ae
sends no colour at all, only bold, reversed and the like.

## The echo line

The last line, with no background. What it shows, by its symbol, whose
colour is the only one; the text stays `fg`:

| | |
|---|---|
| `✓` in `live` | what you asked was done |
| `✗` in `error` | it wasn't, or not all of it. What you typed, in bold |
| no symbol | a value, a question, something to know |
| `>`, or a pending prefix like `@`, in `accent` | the command line, the keys so far |

- A key is bold, in `fg`, and what it does is in `muted`. A prompt's label
  is in `muted` too.
- `u undo` follows a message only when `u` in that window does undo it:
  after a replace. In the review `u` rejects a hunk, so nothing there says
  so.
- The way out (`esc`) of a pending prefix and of the review is at the
  right end.
- A destructive option is last, in `error`.

**One hint, at the right**, only while there is nothing else on the line:
an agent that asks comes first, in `agent` ("claude-code waits · answer in
its own terminal", where `@ a` goes), then the hunks to review (`@ h
review`, in Visual, where the keys do it), or else nothing. What a notification on the screen already says is left out, and the
next one takes its place: that the same agent waits, or the key to the
review. When the notification goes, or while do not disturb holds it, the
line says it again. The modeline's `claude-code asks` stays through both.
In `*config*` with an error, the only hint is the key that goes to
it.

## The lists

Everything opened to choose from or to read in passing has one look: the
palette, the files, the checkpoints, the buffers, the windows, the lists,
and the texts to read. It floats over the text, which stays in
`ui.backdrop`. From the top:

| Part | Shows |
|---|---|
| title bar | Dark ink on `accent`, bold: the list's name and the count, `commands · 132`, or `commands · 9 of 132` while a filter hides some. It ends at the lines at the sides: the two cells there are half blocks, `▐` and `▌`, in `accent` |
| the filter | `›` in `accent`, what you typed in `fg`; empty, what to do in `dim` |
| rows | See below |
| keys | The list's own, in bold `fg`, what each does in `muted`, ` · ` in `dim`. The way out is at the right end. A message about the list takes this line's place |
| `= >command` | The command line that does what choosing the selected item does: `=` in `dim`, `>` in `accent`, the command in `muted` |

The lines at the sides and under it are in `accent`, because it has the
focus; the ones inside are in `line`.

**The box is as high as what it has when it opens**, up to 60% of the
screen, and neither typing nor moving changes that: with no match, the
reason is in the first row and the rest stays blank. It grows only while
files are still being found. A list with a preview (the checkpoints, `* h`
and `* @`) opens at the full 60%, since each item's preview has its own
length. The keys, or the `=` line, are the last row
before the bottom border.

**A list's frame is square**, as its title bar is: `└` and `┘` at the
bottom. The lines across are in `line` and stop a column before each side,
where the text does: they don't join it. The line beside a preview joins
them with `┬` and `┴`, in `line`. The notifications are square too; the
other boxes (the scratchpad, the review's) keep their round corners.

**A row** has what the item is, then at the right its area in `dim`, or in
its author's colour, and its key in bold `fg`. A section's title is `dim`.
The letters the filter matched are in `accent`, bold. On the selected row
everything is in dark ink on `selected`, and a matched letter is told by
its weight.

**The `=` line** is there only in a list where a command does the same as
choosing: the palette, the windows and the lists. In `* h` only the
checkpoint `review-open` starts from has one, and past the ninth window
there is none: the keys are then the last row. The files, the buffers, `* @` and
`? Space` have no such command, and no line.

**The files** (`ctrl+o`) are a name and, in `dim`, its folder. Before the
name is the margin's bar, of who changed the file since the last commit:
of several, the one that most needs a review. ae only knows it of the
files that are open; the others have no bar, which doesn't say that they
haven't changed. At the right, `● 3`: the file's hunks to review, open or
not.

**A checkpoint's preview** has the first hunk since it: the file and which
hunk it is on a line, who wrote it (`◆ claude-code · session a1b2`) in the
author's colour, and the diff with the review's faint backgrounds.

**A small terminal**, under 60 columns or 15 rows, has the same parts over
the whole screen, with no lines around and no preview. As the height goes,
so do the `=` line, the lines across, the keys and the title bar, in this
order.

**Without colours** the title bar and the selected row are reversed.

### The config screen

`>config` ([config.md](config.md#the-config-screen)) is a buffer too,
`*config*`, with your `config.toml` beside it:

- A group's name is in bold `muted`, and an option's in `fg`. Its key and
  the `=` are in `dim`; the value is in `fg`, bold when it isn't the
  default.
- At the right, where a value that isn't the default comes from: yours in
  `muted`. One the project sets always says so, in `attention`, because
  yours has no effect.
- The row the cursor is on is a list's selected one.
- **Its values** open in a list over the screen's own window, so the file
  they go to isn't dimmed. The `=` line there is what will be written, with
  the place in `accent`. In a list where several can be marked, `✓` is in
  `live`.
- **A number** is typed in its row, with the cursor on it, and the mode's
  block says INSERT.
- **What was just written** is marked in the file: `▌` in `accent`, the
  cursor line's faint background, and "by the screen · now" in `dim` at the
  end of the line. It goes when you edit the file.
- **The project's file** is under yours, after a line in `line`: its name,
  its text, and a `▲` in `attention` that says how many options it wins on.
- **With an error**, `✗` in `error` with the file, the line and what is
  wrong; the options are all in `dim` and no row is selected. In the file,
  the line has `✗` in the margin, a faint `error` background, and the
  message at its end. The echo line has only the way there: `enter opens
  line 6`.

### The messages

`* >` is a buffer, `*messages*`, and not one of these lists: you can
search it, select in it and copy from it. Each message is a line:

- The time, `14:31`, in `dim`.
- The mark of its notification, in the same colour: `◆` an agent, `▲` an
  alarm, `✗` an error, none for the rest.
- The source and what it said. New, the source is bold, in the mark's
  colour or in `fg`, and the text is in `fg`. Read, both are in `muted`.

## The notifications

What happens on its own is told in the top-right corner
([ADR 0026](decisions/0026-placement-notifications-scratchpad.md) §3), at
most three at a time:

```
┌─ ◆ claude-code ──────────── @ a ─┐
│ asks for permission              │
│ in its terminal        2 min ago │
└──────────────────────────────────┘
┌─ ▲ biji ───────────────── 14:30 ─┐
│ Call the dentist                 │
└──────────────────────────────────┘
┌─ ◆ claude-code ──────────── @ h ─┐
│ finished · ● 6 hunks             │
└━━━━━━━━━━━━━━━━━━━━━─────────────┘
                      +2 more · * >
```

| Who tells | Mark | Its lines, mark and name |
|---|---|---|
| an agent | `◆` | `agent` |
| an alarm that isn't the AI's | `▲` | `attention` |
| an error: an agent that stopped on one, a configuration that didn't load | `✗` | `error` |
| background work | none | the lines in `line`, the name in `muted` |

- **The box** is on `panel`, square, and as tall as its text: one or two
  lines, and a quiet one in `dim` where there is something to add.
- **The right corner** has the action's key, in `accent`, read from your
  keymap. With no key it has a fact, in `dim`: an alarm's time. Otherwise
  nothing: what just arrived is always "now".
- **The end of the quiet line** has the fact when the corner has a key:
  for how long an agent has waited, from a minute on. Where both don't
  fit, the words get fewer ("in its terminal"), or go; the time is never
  cut.
- **The bottom line is the time left:** `━` in the source's colour, and
  `─` in `line` for what passed. One that stays until you see it has a
  plain line. Without colours the two characters are the same.
- **An agent that asks for permission** says for which tool, in bold, if
  its hooks do ([observacao.md](observacao.md)). The answer is given in
  its own terminal, and `@ a` goes there
  ([how](observacao.md#going-to-an-agents-terminal)). It stays until you
  go, or until the agent goes on.
- `●` in an agent's text is what it left to review, in `agent`.
- On the desktop the title starts with the same mark, so the notification
  daemon can colour it: `contrib/themes/fossa/dunstrc`.

## The authorship list

`@ -` lists the file's edits, the newest first. One author's edits in a
row, no more than ten minutes apart, are a block: the name (an agent's
with its `◆` before it) and the time on its first line, then `│` in the
author's colour. The commits that changed the file are between them, in
`dim`, with their short hash.

`@ o` is reserved for the origin view (where a line came from). Nothing is
bound to it yet.

## The code

Code has the logo's aqua scale for its structure (keywords, definitions,
constants, types) and blue-greys for the rest. The pure `#2dd4bf` is in no
token: it is the cursor's, the focus's, the mode's block's and yours in
the margin. No other role's colour is ever in code either, but for the
greys, which are text.

There are two themes, chosen with `theme` in `config.toml`: `fossa`, the
default, and `fossa-matrix`, all in aqua, for reading at length.

| Scope | What | fossa | fossa-matrix | Style |
|---|---|---|---|---|
| `keyword` | | `#5eead4` | the same | bold |
| `definition` | a function's or a type's name, where it is defined | `#e6fffa` | the same | bold |
| `constant`, `number` | constants, numbers, booleans | `#ccfbf1` | the same | bold |
| `type` | types and constructors, where they are used | `#a7f3e4` | the same | |
| `string`, `code` | strings, and Markdown's code | `#8fcfc5` | `#99f6e4` | |
| `text` | the rest | `#d6e4ea` (`fg`) | `#b6e8e0` | |
| `builtin`, `punctuation`, `operator` | `self`, `( , ;`, `= ->` | `#8a9ba6` (`muted`) | `#4fb3a6` | |
| `comment` | documentation too | `#7a8995` | `#3f8f86` | italic |
| `heading` | Markdown's | the text's | the text's | bold |
| `link` | Markdown's | the text's | the text's | underline |
| `ui.margin` | the line numbers | `#71808b` (`dim`) | `#3f8f86` | |

- **A type is semibold in the design, and normal here**: a terminal has only
  normal and bold. In bold, a signature would have nothing left to stand
  out from.
- **In a search match and in marked text, the text is in `fg`**, whatever
  the token, and keeps its weight. A comment there would be at 2.6:1 on
  `match` and 3.4:1 on `region`, and punctuation at 3.3:1 and 4.2:1. In a
  window that isn't active, marked text is dimmed as the rest is.
- **On the cursor's line, what is in `dim` elsewhere is in `muted`**: an
  external change's `┆`, the `↪` of a line that wraps, a message's time.
  There `dim` is at 4.35:1.
- **A comment is a little lighter than `dim`** in fossa: `dim` would be at
  4.35:1 on the cursor's line, and `#7a8995` is at 4.93:1.
- Every token is at 4.5:1 or more on the background, on the cursor's line,
  and on `match` and `region` with that rule, in both themes. The tests
  compute it.
- Everything else in fossa-matrix is fossa's. It was drawn on `#060b0d`:
  ae doesn't paint the background, so that is for the terminal to set.

## The terminal's own colours

`contrib/themes/fossa/` makes the terminal, and dunst's notifications,
fossa too; see "The
terminal in fossa" in [config.md](config.md#the-terminal-in-fossa).
