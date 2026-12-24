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
| `line` | `#26323c` | 1.47 | 1.41 | An idle border (`ui.list.border`); the text behind an open list (`ui.backdrop`) |
| `fg` | `#d6e4ea` | 14.79 | 14.23 | Text (`text`, `ui.list`), titles and keys (`ui.list.title`, `ui.list.key`) |
| `muted` | `#8a9ba6` | 6.71 | 6.45 | A notification of background work (`ui.notice`), an external author (`ui.author.external`), punctuation |
| `dim` | `#71808b` | 4.73 | 4.55 | Line numbers, metadata in lists (`ui.list.dim`), an inactive modeline's text, comments |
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
  `agent`, another person in `other`, and external in `muted`, dashed. A
  terminal's text can't be dashed: until the margin's stage, external is
  only `muted`. A plugin's edit counts as external.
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
