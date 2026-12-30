# Ashilla in ae

Ashilla is the small Lisp that ae's light packages are written in
([ADR 0025](decisions/0025-ashilla-for-the-light-tier.md)). It is a
project of its own, [alton-systems/ashilla](https://github.com/alton-systems/ashilla),
and any program may embed it (MPL-2.0). There you find
[the language](https://github.com/alton-systems/ashilla/blob/main/docs/language.md):
its data, its forms, capabilities, limits and edit transactions; and
[how it was tested](https://github.com/alton-systems/ashilla/blob/main/docs/report.md).

This page is about ae as its host: where you write Ashilla in ae, what
your code holds there, and how packages ship.

You can try it in ae right away: type `>` for the command line, then
an expression starting with `(` (see "The `>(` line" below), or open
`*scratch*` with `>scratch` and evaluate with `,` (see "Evaluating in
a buffer"). Your own commands go in `init.ashl`, and ae ships packages written in
it (see "Packages").

## The `>(` line

`>` opens ae's command line. When its first character is `(`, the line
is an Ashilla expression, and `Enter` evaluates it:

```
> (+ 1 2)
3
```

It runs in an engine of your own session, made the first time you use
it and kept until you quit ae, so a definition stays for the next
line:

```
> (define (shout s) (string-append s "!"))
> (shout "hi")
"hi!"
```

A number is an integer or an exact rational, and a rational shows as a
fraction, however it was written. `number->decimal` gives it as a decimal,
in a string
([numbers](https://github.com/alton-systems/ashilla/blob/main/docs/language.md#numbers)):

```
> (+ 0.1 0.2)
3/10
> (number->decimal 0.53)
"0.53"
```

The value goes to the echo area. One too wide for it, or a string with
several lines, goes to the read-only `*ashilla*` buffer instead, in the window along
the bottom; the focus stays where you were (docs/config.md, "Window
rules").
`(` as the first character of the empty palette (`* Space`) opens the
same line.

Your session's engine holds two capabilities, in `caps`:

- `buffer`: reading and editing the buffer that was active when you
  pressed `Enter`;
- `files`: reading files. Inside the project, reads just happen; one
  outside it asks ae's approval flow, and no policy allows it yet, so it
  is refused and the refusal is recorded (`ae --permissions`).

```
> (car (buffer-read (map-ref caps 'buffer)))
12
```

What you edit from here is yours: it appears in the history as your
edit, named `ashilla`, and `u` undoes it.

A line has a second and 50 million units of fuel, and the engine has
32 MiB. ae gets a copy of the value, which counts too: it has to fit in
what is left, with a part that is in several places copied for each
([limits](https://github.com/alton-systems/ashilla/blob/main/docs/language.md#limits)).
Running out of any of them, or an error nothing caught, ends
that line with a message, and your definitions stay. If the VM itself
hits a bug, the message says so and your session starts over; ae
keeps running either way.

## Evaluating in a buffer

In a `.ashl` buffer, or in `*scratch*` (a buffer to try Ashilla in,
there from startup and in `* b` as in Emacs, and opened with
`>scratch`, which shows it in the scratchpad; it lives as long as ae does), `,` evaluates, as
`C-x C-e` does in Emacs. In Lisp's quasiquote, a comma means "evaluate
this".

| Keys | Evaluates |
|---|---|
| `, ,` | the expression at the cursor: the innermost list around it, the list just before it, or the word there |
| `, a` | the whole buffer |
| `,` with a selection | the selection |

It runs in the same engine as the `>(` line, with the same
capabilities and limits, so a definition evaluated in a buffer is there
for the line too. The value shows dimmed at the end of the line where
the expression ends, until you next edit the buffer:

```
(define (sq x) (* x x))
(sq 12)  ⇒ 144
```

The value also goes to the echo area, or to `*ashilla*` when it is too
long. An error is a message. In any other buffer, `,` only says where it
works.

## Pasting into a text line

`Alt+y` pastes ae's own clipboard (what `c` or `x` copied) into the
open text line: the `>` line, the palette, search, replace and the
lists' filters. The terminal's paste goes there too.

Pasting several lines into the `>(` line evaluates each expression in
order. It shows the last value, and stops at the first error, saying
which expression failed:

```
> (define n 1)
  (car n)
  (define n 2)
Ashilla, expression 2 of 3, (car n): error: car: expected a pair, got 1
```

The same goes for the empty `>` line or the empty palette, when what
you paste starts with `(`.

## init.ashl

`init.ashl` is your own configuration in Ashilla. It lives next to
`config.toml`, in `$XDG_CONFIG_HOME/ae/init.ashl` (docs/config.md),
never in a project: a project can't run code in ae. ae doesn't read it
when it starts. It loads the first time something needs it: the palette
(`* Space`), `? Space`, or a name on the `>` line.

Its commands are data: a global `commands`, a list with one entry per
command, `(name description effects procedure)`.

```scheme
;; Puts "> " at the start of every line of the active buffer.
(define (quote-lines)
  (let* ((b (map-ref caps 'buffer))
         (read (buffer-read b))
         (text (car (cdr read))))
    (buffer-edit b (car read)
      (let loop ((i 0) (edits (list (list 0 0 "> "))))
        (cond ((= i (string-length text)) edits)
              ((= (string-ref text i) 10)
               (loop (+ i 1) (cons (list (+ i 1) (+ i 1) "> ") edits)))
              (else (loop (+ i 1) edits)))))))

(define commands
  (list (list 'quote-lines "Quote every line of the buffer" '(buffer.edit) quote-lines)))
```

- `name` is a symbol of lowercase letters, digits and dashes. A name
  the key system already has keeps its own command: yours is left out.
- `description` is what the palette shows.
- `effects` is what the command may do: `buffer.edit` (read and edit
  the active buffer), `fs.read` (read files), `buffer.open` (open
  buffers of its own), or `'()` for nothing outside itself.
- `procedure` takes no arguments.

The commands appear in the palette, under "Yours (init.ashl)", on the
`>` line, and in `? Space`, which tells their declared effects. They
have no keys yet.

A command holds only the capabilities of the effects it declared, and
only while it runs: `buffer` (for `buffer.edit`), `files` (for
`fs.read`) and `buffers` (for `buffer.open`), in `caps`. One that didn't declare `buffer.edit` finds no
`buffer`; a capability kept in `state` for later is revoked once the
run is over. What a command edits is yours, as on the `>(` line, and
`u` undoes it.

A command speaks only on purpose: the string it returns is its
message, shown in the echo area (or in `*ashilla*` when it has several
lines or doesn't fit). Any other value it returns shows nothing: a
number (an integer or a rational), a list, or the version `buffer-edit` returns, so a command that
ends with its edit is quiet. An error still says what went wrong.

```scheme
(define (count-lines)
  (let* ((text (car (cdr (buffer-read (map-ref caps 'buffer)))))
         (n (let loop ((i 0) (n 1))
              (cond ((= i (string-length text)) n)
                    ((= (string-ref text i) 10) (loop (+ i 1) (+ n 1)))
                    (else (loop (+ i 1) n))))))
    (string-append (number->string n) " lines")))
```

`init.ashl` runs in an engine of its own, not your session's, with two
seconds and 200 million units of fuel for loading and for each run. An
error while loading it (a syntax error, an error nothing caught,
running out, a malformed `commands`) is a message, and ae runs on
without your commands. Saving `init.ashl` from ae loads it again.

## Values in ae's Rust

A value reaches ae as an `ashilla::Data`, in
`crates/ae/src/ashilla_host.rs`. Two things to know when you write code
that takes one:

- **A number may be `Data::Ratio`**, not only `Data::Int`. It is always in
  lowest terms and never an integer: `4/2` arrives as `Data::Int(2)`. So
  where only an integer will do, match `Data::Int` and refuse the rest, and
  where any number will, match both.
- **The engine can say where a string or a number was written.** After a
  call, `Package::place(&[1])` gives the place of item 1 of the result, and
  `Package::error_place()` that of the value the error is about: a byte
  range, and which source it is in, counted as `Package::source()` does.
  Ask before the next call, which forgets them. What was computed has no
  place, nor has what ae passed in. The
  [README](https://github.com/alton-systems/ashilla#where-a-value-was-written)
  has an example.

ae doesn't use places yet: an error is a message, without its place.

## Capabilities in ae

What a capability is, and how one is narrowed or passed on, is in
[the language's page](https://github.com/alton-systems/ashilla/blob/main/docs/language.md#capabilities).
This is what ae adds.

In ae, a capability can do only what its effect allows: `fs.read` is
ae's `read-file`, `buffer.edit` and `buffer.open` are its
`write-buffer`, and a use that
needs approval goes through the same permission policy and decision
log as an AI agent's (`ae --permissions`). Every use, allowed or
refused, is recorded.

**Opening a buffer.** `(buffer-open cap "outline" text)`, with a
capability for `buffer.open`, shows `text` in the read-only buffer
`*outline*`: a new one, or the one the same package opened before,
brought up to date, with your place in it kept. The name is lowercase
letters, digits and dashes. The capability reaches only the package's
own buffers: a file's, one of ae's (`*review*`, `*scratch*`...) and
another package's are refused. A package says what, never where: the
window rules place the buffer (docs/config.md, "Window rules"), and the
function takes no place. It opens when the call is over, even if the
call failed later. A package has at most 8 buffers open, each with at
most 8 MiB of text.

## Edits in ae

How an edit works is in
[the language's page](https://github.com/alton-systems/ashilla/blob/main/docs/language.md#edit-transactions):
against the version read, all or nothing. In ae:

- One `buffer-edit` is one entry in the buffer's history and one undo
  step, however many changes it carries. A package's edits are by the
  package, and the `>(` line's are yours.
- The line reads (`buffer-line-count`, `buffer-line-of`, `buffer-line`)
  come from the buffer's own index of lines, so they cost the same in a
  long buffer as in a short one.
- `buffer-selections` gives the active window's selections, for its
  buffer; another buffer gives the one place its cursor was left.
- The selections given to `buffer-edit` are where the active window's
  cursors go, and undo brings them back to where they were. Given as many
  as were read, each takes the place of the one it was read as, and stays
  a selection even where its anchor meets its head. Without them, the
  cursors follow the edit as they follow any.

## Packages

A package is Ashilla source with a manifest, `package.toml`, beside
it. ae ships its official packages inside itself, in
`crates/ae/packages/<name>/`, and loads one the first time one of its
commands runs, in an engine of its own. The first is `lines`: `- k`
and `- l`, move-line-down and move-line-up, were ae's own Rust and are
now this package, with the same keys, behaviour and tests.

Why that command: of the commands ae had, the ones that only transform
the buffer's text all act where the cursors are, and moving lines is
the smallest of them that changes text and nothing else (no state,
no prompt, no mode). It needed the package to see the cursors and to
say where they land, which is why `buffer-selections` and the fourth
argument of `buffer-edit` exist; and to read only the lines it moves,
which is why the line reads do. A move costs the same in a 200,000-line
buffer as in a 100-line one.

### The manifest

```toml
name = "lines"
version = "0.1.0"
license = "GPL-3.0-or-later"
description = "Move the lines the cursors and selections touch, one line down or up"
effects = ["buffer.edit"]
commands = ["move-line-down", "move-line-up"]
source = "lines.ashl"

[messages.en]
edge = "The line is already at the edge."

[messages.pt-BR]
edge = "A linha já está na ponta."
```

| Field | What it is |
|---|---|
| `name` | lowercase letters, digits and dashes; the engine's name |
| `version` | `major.minor.patch` |
| `license` | spelled as in Cargo and SPDX; an SPDX name ae can ship: `GPL-3.0-or-later`, or one compatible with it (`LGPL-3.0-or-later`, `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `MPL-2.0`) |
| `description` | one line about it |
| `effects` | what its commands may do, together: `fs.read`, `buffer.edit`, `buffer.open`. Each command declares its own, within these |
| `commands` | the commands it defines, so ae knows what to load it for before it does. Its source must define exactly these |
| `source` | its `.ashl` file, beside the manifest |
| `[messages.<language>]` | what it says, by language; English is required when there are any |

| `[[window_rule]]` | where its buffer opens, as in `config.toml`: only for the buffer named after the package, `*<name>*`, and only with the effect `buffer.open`. Your own rules win |

```toml
# A package named "outline" suggests a column on the left.
[[window_rule]]
buffer = "*outline*"
open = "side"
edge = "left"
columns = 30
```

Any other field is an error. ae checks every shipped manifest in its
tests.

### The source

Its commands are data, as in `init.ashl`: a global `commands`, a list
of `(name description effects procedure)`. Before its source loads, the
package has `messages`, a map from each message's name (a symbol) to its
text in the language ae speaks, falling back to English one by one:

```scheme
(define (move-line-down)
  ...
  (if (null? edits)
      (map-ref messages 'edge)          ; a string: shown as a message
      (begin (buffer-edit b version edits landed) (if #f #f))))
```

A key system's action with the name of a package's command runs the
package's: the keys, the palette and `? Space` are the key system's, as
before. A command holds the capabilities of the effects it declared
only while it runs, like `init.ashl`'s. A command of an official
package that runs from your keys acts for you: its edits are yours,
journaled under the command's name, and `u` undoes them. As with
`init.ashl`, the string a command returns is its message, and any other
value shows nothing.
Running out of time (two seconds), fuel or memory (64 MiB) ends the run
with a message; a bug in the VM drops the package, and its next use
loads it again.
