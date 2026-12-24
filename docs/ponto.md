# ponto in ae

ponto is the design system of the ishell family
([ADR 0027](decisions/0027-ponto.md)). This is the reference for ae: what
each colour means, its value in the "abissal" palette, and where ae uses
it. The values are in `crates/ae-config/src/ponto.rs`; the theme that
gives each `ui.*` scope its role is in `crates/ae-config/src/theme.rs`.

**The roles are fixed. A theme changes only their values.**

## Roles

Contrast is WCAG 2's ratio against `bg` and against `panel`. Text needs
4.5 on both, and the tests compute it.

| Role | Value | On `bg` | On `panel` | Where |
|---|---|---|---|---|
| `bg` | `#0a0f14` | – | 1.04 | Reference only. Ink on `selected` and on a secondary cursor |
| `panel` | `#0f1419` | 1.04 | – | Boxes: lists, notifications, floating windows (`ui.list`); an inactive modeline |
| `line` | `#26323c` | 1.47 | 1.41 | An idle border (`ui.list.border`); the text behind an open list (`ui.backdrop`); faint, behind the cursor's line (`ui.cursor.line`) |
| `fg` | `#d6e4ea` | 14.79 | 14.23 | Text (`text`, `ui.list`), titles and keys (`ui.list.title`, `ui.list.key`), the cursor line's number (`ui.margin.current`) |
| `muted` | `#8a9ba6` | 6.71 | 6.45 | A notification of background work (`ui.notice`), an external author (`ui.author.external`), punctuation |
| `dim` | `#71808b` | 4.73 | 4.55 | Line numbers and an external change's bar (`ui.margin`), metadata in lists (`ui.list.dim`), an inactive modeline's text, comments |
| `accent` | `#2dd4bf` | 10.34 | 9.94 | The cursor (`ui.cursor`, `ui.cursor.secondary`), you (`ui.author.you`); later the focus and the mode |
| `teal-dark` | `#1e8a9a` | 4.73 | 4.55 | The logo's gradient |
| `selected` | `#f5c26b` | 11.74 | 11.29 | The background of the chosen list item, only (`ui.list.selected`) |
| `agent` | `#d49a4a` | 7.81 | 7.51 | What an AI agent wrote or says (`ui.author.agent`, `ui.diff.ai`, `ui.notice.ai`, `ui.state.ai`) |
| `other` | `#6ea8ff` | 7.98 | 7.68 | Another person (`ui.author.other`) |
| `live` | `#86efac` | 13.70 | 13.18 | Added, accepted, ok (`ui.diff.added`, `ui.replace.new`) |
| `error` | `#ef4444` | 5.11 | 4.92 | An error, a denial, something removed or destructive (`ui.state.error`, `ui.notice.error`, `ui.diff.removed`) |
| `attention` | `#a78bfa` | 7.07 | 6.80 | Needs you and isn't the AI: an alarm, a search with no match (`ui.notice.alarm`, `ui.state.attention`) |
| `region` | `#23384a` | 1.59 | 1.53 | The background of marked text (`ui.selection`) |
| `match` | `#134e4a` | 2.03 | 1.95 | The background of the current search result (`ui.replace.current`) |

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
  review", in its author's colour.
- **The author is shown in four ways:** you in `accent`, an agent in
  `agent`, another person in `other`, and external in `muted`, dashed
  where there is a bar (the margin's `┆`, in `dim`). A plugin's edit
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

## The margin

Three columns at the left of a file's text:

| Column | Shows |
|---|---|
| marker | `●` on every line of a hunk to review, in its author's colour. One mark to a line: `●` to review, then `◆` a note, then `E` a diagnostic. Only `●` exists yet |
| number | the line's, in `dim`; the cursor's line in `fg`, bold. `line_numbers = false` hides only this column |
| change | the line against the last commit: `▌` added or changed, in its author's colour; `┆` in `dim`, the same by someone external or unknown; `▔` on the line after something deleted. Nothing: as in the last commit |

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
colour, the rest in `dim`. It has no key.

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

## The authorship list

`@ -` lists the file's edits, the newest first. One author's edits in a
row, no more than ten minutes apart, are a block: `◆`, the name and the
time on its first line, then `│` in the author's colour. The commits that
changed the file are between them, in `dim`, with their short hash.

`@ o` is reserved for the origin view (where a line came from). Nothing is
bound to it yet.

## Syntax

Only blue-greys, never a role that says something: colour in the text is
left for authorship and state.

| Scope | Value | Style |
|---|---|---|
| `keyword` | `#eef6f9` | bold |
| `text` | `#d6e4ea` | |
| `type` | `#c4d2d9` | |
| `number`, `constant` | `#b5c3ca` | |
| `string`, `code` | `#a9bcc6` | |
| `punctuation` | `#8a9ba6` | |
| `comment` | `#71808b` | italic |
| `heading` | the text's | bold |
| `link` | the text's | underline |

## The terminal's own colours

`contrib/themes/abissal/` makes the terminal abissal too; see "The
terminal in abissal" in [config.md](config.md#the-terminal-in-abissal).
