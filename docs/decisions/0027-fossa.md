# 0027 — fossa, the family's design system

> **Note (2026-12-24):** the design system was called **ponto**, and its
> palette and built-in theme **abissal**, until 2026-12-24. Both are now
> called **fossa**, after the abyssal trench. Only the names changed; the
> text below uses the new one throughout.

## Status

Accepted (2026-12-23). Adopted in stages (§5); stages 1 to 5, and
4b, the config screen, are implemented.

Amends [ADR 0010](0010-destaque-de-sintaxe.md) §4 (the reserved state
colours) and the colours of the notifications in
[ADR 0026](0026-placement-notifications-scratchpad.md) §3.

## Context

ae's colours grew one feature at a time: three reserved for a state
(ADR 0010), then the lists' box, the review's preview, the
notifications. "Alarm" came to mean two things, an error in red and
something that needs you in yellow, and the AI was the only author with
a colour. Meanwhile the ishell family, which ae belongs to, got a design
system of its own: fossa.

## Decision

### 1. ae follows fossa, and its palette

**The roles are fixed; themes change only their values.** A role is what
a colour means (`agent`, `error`, `selected`, ...), and it means the same
in every program of the family. fossa is also the name of the palette,
and of ae's built-in theme. [docs/fossa.md](../fossa.md) is the living reference:
each role, its value, its contrast, and where ae uses it.

### 2. The philosophy that binds ae

- **Everything is a command**, with a name, an effect and, where it
  needs one, a confirmation.
- **Nothing happens hidden.**
- **Nothing leaves without you.**
- **Every piece of text has an author.**
- **Your data is yours and lasts.**
- **Undo beats confirming.**
- **Honest about what it knows.**
- **No useless data.**
- **One core, many faces.**
- **Keyboard first.**
- **Made for people who configure.**

### 3. Shape says the state, colour says who

A mark's shape is what is going on, and its colour is whose it is. `●`
always means "to review", drawn in the author's colour. Hunks whose
author isn't known, or is only partly known, are never in the agent's
colour.

### 4. The reserved colours are role colours

The reserved state colours of ADR 0010 §4 (blue for the AI, yellow for
"still to review", red for an alarm) become five roles: `agent`, `other`,
`live`, `error` and `attention`. The rule itself stays: the default
theme's syntax never uses one, and a user's theme that does gets a
warning, never an error. The scopes that show a state or an author are
where they belong, and don't warn.

What "alarm" meant is split in two:

- `attention`: a reminder or an alarm that needs you, and isn't the AI
  (`ui.state.attention`, `ui.notice.alarm`). An alarm about an agent, such
  as one waiting for you, is in the agent's colour.
- `error`: an error, a denial, a destructive command
  (`ui.state.error`, `ui.notice.error`).

`ui.state.alarm`, the old name of `ui.state.error`, still works in a
`theme.toml`.

### 5. In stages

Each is designed and approved before it's built.

1. Colours.
2. The margin and the review.
3. The modeline and the echo line.
4. The lists and the picker.
5. The notifications and `* >`.
6. The start screen and the logo.
7. The top bar, with workspaces.

## Consequences

- The built-in theme is fossa. The one before it, console, is
  `contrib/themes/console.toml`, a `theme.toml` to copy. For it to take
  back what fossa sets, `fg` and `bg` accept `"none"`: the terminal's
  own colour.
- ae still doesn't paint the editor's background. For the terminal's own
  colours to be fossa's too, `contrib/themes/fossa/` has a Kitty
  theme and a base16 scheme.
- Syntax has a new scope, `punctuation`.
- The contrast fossa asks for is computed by the tests
  (`ae_config::fossa`), so a value can't change to one that's hard to
  read.
- Until its stage, a part of the interface keeps its shape and layout:
  an agent's notification still has a `●` even with nothing to review
  (stage 5), and the active modeline is still the terminal's colours
  reversed (stage 3).

## Amendment (2026-12-24): stage 2

What the margin, the line's label, the review and `@ -` look like is in
docs/fossa.md. What was decided to build them:

- **The last commit is read by running `git`**, not with a library: ae
  needs one file's text and its log, and `git` reads every repository
  format. It runs on a thread (the log of `@ -` doesn't, since that is
  asked for), only reads, and never uses the network, not even in a
  partial clone (`GIT_NO_LAZY_FETCH`). Without `git`, the margin has no
  changes and everything else works.
- **Who changed a line comes from the journal**, walked back from the
  text as it is. An edit counts only if its text is really where it says
  (one you never saved is in the journal and not in the file);
  what can't be told is external, never a guess.
- **The review's selection is its buffer's cursor.** The boxes are drawn
  from the diff the buffer always had, so every key works as before. It
  opens on the first hunk to review, and after a decision the cursor
  stays on that hunk, or on the next if it is gone.
- **Left out for lack of data:** the request behind a hunk, and another
  person as an author.

## Amendment (2026-12-24): stage 3

What the modeline and the echo line look like is in docs/fossa.md. What
was decided to build them:

- **A new role, `chip`** (`#1a2229`): the background of the modeline's
  segments, a step above `panel`. `dim` and `error` aren't readable on it
  (3.96 and 4.28), so a quiet name there is in `muted`, and an agent that
  stopped on an error is a block of `error` with dark ink, not red text.
  The console theme has no chip (`"none"`).
- **The mode is a word**, VISUAL, INSERT, REVIEW or SEQ, from the
  translation catalogs, and its first letter in a narrow window. ae has no
  "normal" mode, and never says so.
- **`●` is only for hunks to review.** An agent's state is said by its
  colour, a spinner or a block with a word, never by a `●`; and the `●` is
  never inside an agent's block. (An agent's notification still has one
  until stage 5.)
- **The count is the margin's**: the hunks since the review's checkpoint
  that aren't accepted and aren't only yours, in every file of the
  project, open or not. A closed file is read again only when it, the
  journal or the review changed.
- **An agent's state is only what its hooks said.** They say when a turn
  ends, not when it begins, so an agent is "at work" from its first edit;
  before that its name is quiet. For telling a request for permission from
  "finished, and waiting", the events keep the notification's type.
- **Do not disturb is the word `dnd`**, with how many alarms it holds, in
  `attention`, and not the `◐` of ADR 0026.
- **The branch is read from the files in `.git`**, like the rest of
  `last_commit.rs` that needs no `git`.
- **A message says what it is**: done, an error, or neither. That is new
  data in ae, not a guess from the text, and draws the `✓` and the `✗`.
- **A block's ends are Powerline glyphs only where they are sure to be
  drawn**: Kitty draws them itself; elsewhere they are an option.

## Amendment (2026-12-24): stage 4

What the lists and the messages look like is in docs/fossa.md. What was
decided to build them:

- **One drawing for both sizes.** The list over the whole screen of a
  small terminal was a second one, with the title and the filter on one
  line. It is now the box's, without the lines around.
- **Two new scopes**, `ui.list.bar` and `ui.list.frame`, both `accent`: an
  open list has the focus. `ui.list.border` stays `line`, for the lines
  inside and for the boxes that take no focus, as the notifications.
- **The selected row has no `▌`.** Its background is enough and, without
  colours, it is reversed. `▌` now only says who changed something.
- **The `=` line says only what is true.** It is there when a command does
  exactly what choosing does. No command takes a file, a buffer or a
  checkpoint to compare, so those lists have no line; giving them one is
  for when such commands exist.
- **The file selector computes nothing new for a closed file.** The bar is
  the margin's, so an open file's; while the selector is open, ae keeps
  the margin of every open file up to date, not only of those on screen.
  The `●` count is the modeline's, which already covers the closed ones.
- **The rule about dim text stands inside a rule across:** its words are in
  `dim`, on a line in `line`, because `line` isn't readable (1.41).
- **The messages stay a buffer.** §5 left `* >` for stage 5, and its colours
  came here, but not the box: ADR 0026 §2 opens `*messages*` in the
  window along the bottom, where it can be searched and copied. Its
  columns change from ADR 0026 §3: the kind is now the mark, a message
  not read is told by its colours and weight and not by a `•`. The time
  is still the first column, in the text.

## Amendment (2026-12-25): stage 4b, the config screen

`>config`, which §5 didn't have. How to use it is in docs/config.md, and
what it looks like in docs/fossa.md. What was decided to build it:

- **The list comes from the options' spec** (`crates/ae-config/src/spec.rs`):
  each says its group and what it takes, and an option added there is on
  the screen. A test fails until both catalogs have its label.
- **Only the value's bytes are written.** `toml_edit` reads the file and
  writes the value, but not the whole document: printing one again loses
  its CRLF line endings.
- **The file is an ordinary buffer.** The screen's changes go into it, so
  they are in the history as yours, and `u` in that window undoes them too.
- **Yours only.** Nothing on the screen writes to the project's file, and an
  option that file sets isn't changed in yours from here, where it would
  have no effect.
- **The rule about saying things once is the buffer's**, not the screen's as
  a whole: a buffer declares what it shows, and its own modeline and the
  echo line leave that out. What another window shows changes nothing.
- **A key with no value has an error of its own**, "expected a value after
  =". The parser's says that it expected a string. The rest of its messages
  are still in English.

## Amendment (2026-12-25): stage 5, the notifications

What they look like is in docs/fossa.md. Where they show, how many, and
when they leave is still ADR 0026 §3. What was decided to build them:

- **A box is a panel of who tells.** Its lines, its mark and its name are in
  the source's colour; background work is nobody's, so its lines are `line`.
- **The mark is the same everywhere**: on the screen, in `* >` and at the
  start of the title on the desktop. An agent has `◆` even when it waits
  for you, and what went wrong has `✗`, so stage 4's `▲` for those two in
  `* >` is gone.
- **The time shows only when it says something:** for how long an agent
  waits, counted from its hook's event, or when an alarm was for.
- **The text no longer repeats the source**, which is on the border.
- **Which tool a permission is for is said only if the `Notification` hook
  has it**, as `tool_name`. Claude Code 2.1.358 sends none there. Only the
  name is kept, never what the tool was asked to do. (Since 2026-12-26 it
  comes from the `PermissionRequest` hook: [ADR 0009](0009-integracao-por-observacao.md),
  amendment of that date.)
- **ae tells the desktop how long a notification stays** (OSC 99's `w`):
  `notification_seconds`, or 0, never, for an alarm.
- **In the dunst file a click goes to ae.** dunst's own default for the
  left button only closes the notification, so the file sets it.

## Amendment (2026-12-25): the lists' proportions

Stage 4 in real use: an almost empty list looked broken. What changed is in
docs/fossa.md, "The lists". What was decided:

- **The lines across don't join the sides.** `├` and `┤` were in `accent` and
  the line in `line`, so they looked like loose ends. The lines now stop a
  column before the sides.
- **The box opens at the height of what it has, and keeps it while you
  type.** The checkpoints' opens at the most it can have, as it did:
  each one's preview has its own length, and moving must not change the
  box either.
- **No row is kept for a `=` line that isn't there.** The keys take its
  place; the row goes to the list, so the box doesn't change.
- The title bar stays as it was.

## Amendment (2026-12-26): the code theme

§4 said that code has only blue-greys. Now it has the logo's aqua scale for
its structure and blue-greys for the rest; the values, the two themes and
the rule are in docs/fossa.md, "The code". What stays from §4: no reserved
colour is in the default themes' code, and the accent isn't either. What was
decided to build it:

- **`theme` names a built-in theme**, and `theme.toml` still goes over it,
  field by field. It is yours, not the project's. No key switches it:
  `>config` does, and the theme changes when the file is saved.
- **Three new scopes**, `definition`, `operator` and `builtin`. A theme that
  doesn't have them gets fossa's, so console says them too.
- **What a name is comes from the grammar and from Rust's conventions**, not
  from the compiler: a name in capitals is a constant, one that starts with
  a capital is a type or a constructor. A single capital used as a value is
  a type to ae, even when it is a constant.
- **The text in a match and in marked text is in `fg`**, a field of
  `ui.replace.current` and `ui.selection*`, so a theme can give it back with
  `"none"`. The new text of a replacement keeps its own colour.
- **The base16 scheme's code slots are the default theme's**, but `base08`,
  which is an error's too. The terminal's 16 colours stay fossa's roles:
  there, red and green say something.
