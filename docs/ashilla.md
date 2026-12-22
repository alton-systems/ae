# Ashilla

Ashilla is the small Lisp that ae's light packages are written in
([ADR 0025](decisions/0025-ashilla-for-the-light-tier.md)). Source
files end in `.ashl`. It looks like Scheme, and if you have written
some Scheme or Clojure you can read it already. It is not trying to be
a general Lisp, though: it is a language for packages that live inside
an editor, can be stopped at any moment, and reach the outside world
only through what they were given.

This page is for people writing Ashilla. The implementation is
`crates/ashilla`; the reasons behind the design are in
[the spike's report](spikes/lisp.md).

You can try it in ae right away: type `>` for the command line, then
an expression starting with `(` (see "The `>(` line" below), or open
`*scratch*` with `>scratch` and evaluate with `,` (see "Evaluating in
a buffer"). Your own commands go in `init.ashl`. Packages come next.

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

The value goes to the echo area. One too wide for it, or a string with
several lines, goes to the read-only `*ashilla*` buffer instead.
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
32 MiB. Running out of any of them, or an error nothing caught, ends
that line with a message, and your definitions stay. If the VM itself
hits a bug, the message says so and your session starts over; ae
keeps running either way.

## Evaluating in a buffer

In a `.ashl` buffer, or in `*scratch*` (`>scratch`, a buffer to try
Ashilla in, which lives as long as ae does), `,` evaluates, as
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
  the active buffer), `fs.read` (read files), or `'()` for nothing
  outside itself.
- `procedure` takes no arguments.

The commands appear in the palette, under "Yours (init.ashl)", on the
`>` line, and in `? Space`, which tells their declared effects. They
have no keys yet.

A command holds only the capabilities of the effects it declared, and
only while it runs: `buffer` (for `buffer.edit`) and `files` (for
`fs.read`), in `caps`. One that didn't declare `buffer.edit` finds no
`buffer`; a capability kept in `state` for later is revoked once the
run is over. What a command edits is yours, as on the `>(` line, and
`u` undoes it.

`init.ashl` runs in an engine of its own, not your session's, with two
seconds and 200 million units of fuel for loading and for each run. An
error while loading it (a syntax error, an error nothing caught,
running out, a malformed `commands`) is a message, and ae runs on
without your commands. Saving `init.ashl` from ae loads it again.

## A first look

```scheme
;; Count the lines of a buffer that are longer than `limit`.
(define (long-lines text limit)
  (let loop ((i 0) (start 0) (count 0))
    (cond ((= i (string-length text))
           (if (> (- i start) limit) (+ count 1) count))
          ((= (string-ref text i) 10)            ; a newline
           (loop (+ i 1) (+ i 1) (if (> (- i start) limit) (+ count 1) count)))
          (else (loop (+ i 1) start count)))))

(define (report)
  (let ((text (car (cdr (buffer-read (map-ref caps 'buffer))))))
    (long-lines text 80)))
```

Nothing here is unusual for a Lisp. What is particular to Ashilla is
`caps`: the package didn't open the buffer, it was handed a capability
for it.

## Data

| type | written | notes |
|---|---|---|
| booleans | `#t` `#f` (`#true` `#false`) | only `#f` is false: `0` and `'()` are true |
| integers | `42` `-7` | 64-bit. Overflow is an error, never a wrap or a bignum |
| strings | `"line\n"` | immutable UTF-8, indexed by byte |
| symbols | `'name` | interned per package |
| the empty list | `'()` | |
| pairs and lists | `(cons 1 '())`, `'(1 2 3)` | dotted pairs too: `'(1 . 2)` |
| vectors | `#(1 2 3)`, `(make-vector 8 0)` | fixed length, mutable slots |
| maps | `(make-map)` | keys are booleans, integers, symbols or strings, compared by content |
| procedures | `(lambda (x) x)`, `car` | |
| capabilities | (none) | only the host makes them; see below |

There are no floats, no characters and no bignums. A string is bytes:
`(string-ref s i)` returns the byte at `i` as an integer,
`(substring s start end)` refuses to cut a character in two, and
`(codes->string '(104 105))` builds a string from code points.

`eq?` is identity, `equal?` compares structure (lists, vectors, maps,
strings). `repr` gives any value's written form as a string.

The base library: arithmetic (`+ - * quotient remainder modulo min max
abs`), comparison (`= < > <= >=`), bits (`bit-and bit-or bit-xor
shift-left shift-right`), predicates (`null? pair? list? symbol?
string? vector? map? procedure? boolean? number? capability? not`),
lists (`cons car cdr list length reverse append list-ref map for-each
filter fold`), vectors (`make-vector vector vector-ref vector-set!
vector-length vector-fill! list->vector vector->list`), strings
(`string-length string-ref substring string-append string=? string<?
number->string string->number symbol->string string->symbol`), maps
(`make-map map-ref map-set! map-delete! map-has? map-keys
map-count`), and `apply`, `error`, `raise`, `eval-in`.

## Special forms

`quote` (and `'x`), `if`, `define`, `set!`, `lambda`, `let`, named
`let`, `let*`, `letrec` (and `letrec*`), `begin`, `cond` (with
`else`), `and`, `or`, `when`, `unless`, `define-syntax`, and `try`.
Square brackets read like parentheses. Comments are `;` to the end of
the line, or `#| ... |#`.

Every call in tail position is a proper tail call, mutual recursion
included, so a loop is a function that calls itself:

```scheme
(define (sum-to n)
  (let loop ((i 0) (acc 0))
    (if (> i n) acc (loop (+ i 1) (+ acc i)))))
```

Recursion that isn't in tail position works too, to whatever depth the
package's memory allows; there is no fixed stack limit.

**Errors.** `(error "message" irritant ...)` raises an error with a
message, `(raise value)` raises any value. `(try expr handler)` runs
`expr`, and if it raises, calls `handler` with the message string or
the raised value:

```scheme
(try (car '()) (lambda (e) 'empty))          ; => empty
(try (raise 'not-found) (lambda (e) e))      ; => not-found
```

Running out of fuel or memory, and the host's interrupt, are not
errors in this sense: `try` can't catch them. They end the whole call.

**Macros** are `syntax-rules`, defined at a module's top level, and
hygienic: a name the template introduces can't capture the user's
variables, and the user's variables can't capture the template's.

```scheme
(define-syntax swap!
  (syntax-rules ()
    ((_ a b) (let ((tmp a)) (set! a b) (set! b tmp)))))
```

A macro is a template. Expanding it runs no code, so there is nothing
at compile time a package could use to do something it couldn't do
at run time. There is no quasiquote.

## Modules, state and reloading

A package's source is a module: its top-level `define`s are the
module's globals. The host loads a chunk of source as a new version of
the module, and can replace the whole module with a new one, while the
package is in use. A function redefined this way changes for every
caller, including closures saved earlier, which look globals up by
name.

So that a version is something the host swaps as a whole, globals
can't be changed at run time: `(set! some-global ...)` is a compile
error. A package keeps what must survive between calls, and between
versions, in `state`, a map every chunk receives:

```scheme
(define (bump)
  (map-set! state 'count (+ 1 (map-ref state 'count 0)))
  (map-ref state 'count))
```

`set!` works on local variables, including ones a closure captured.

## Capabilities

A package can do nothing outside itself on its own. There is no
`open`, no `require`, no environment variable, no way to name a file
or a buffer and reach it. Every effect goes through a **capability**:
an opaque value the host made, which stands for one permission (read
files under one directory, edit one buffer). The only builtins that
reach the host take one as their first argument:

```scheme
(read-file cap "notes/todo.txt")         ; a file under cap's directory
(narrow cap "notes")                     ; a new capability, narrower
(buffer-read cap)                        ; => (version text)
(buffer-edit cap version changes)        ; see "Edit transactions"
```

**Receiving.** A package declares the effects it needs, such as
`fs.read` or `buffer.edit`. The host grants a capability for an effect
the package declared, possibly narrower than the whole of it, and
names it in `caps`, a map every chunk's top level receives:

```scheme
(define (fs) (map-ref caps 'fs))
```

Nothing in the language can make a capability: there is no
constructor, an integer is not one, and printing one shows only
`#<capability>`. A value that merely looks like one is refused by the
host.

**Narrowing.** `(narrow cap "dir")` returns a new capability for a
subdirectory. It can't be widened back: `..`, absolute paths and
symbolic links that lead out are all refused, and narrowing a
narrowed one only goes further in. Use it to hand on less than you
hold.

**Passing on.** Inside a package a capability is an ordinary value:
pass it to a function, keep it in `state`, close over it. To run code
with only some of your authority, give it to `eval-in`, which compiles
a string with nothing visible but the base library and the bindings
you list:

```scheme
(eval-in (list (cons 'docs (narrow (fs) "docs")))
         "(read-file docs \"index.txt\")")
```

That code can't see your globals, your locals, `caps` or `state`;
only `docs`.

In ae, a capability can do only what its effect allows: `fs.read` is
ae's `read-file`, `buffer.edit` is its `write-buffer`, and a use that
needs approval goes through the same permission policy and decision
log as an AI agent's (`ae --permissions`). Every use, allowed or
refused, is recorded.

Between packages, capabilities don't travel by themselves. Only plain
data crosses from one package to another; a capability crosses only
when the host passes it on, and only to a package that declared its
effect. The host records every grant, narrowing, hand-over and use,
and when it revokes a capability, everything narrowed or passed on
from it stops working too.

## Limits

Each package runs under limits the host sets, and none of them can be
caught or lifted from inside:

- **Memory.** Each package has its own budget (64 MiB by default),
  and everything it makes is charged to it before it is allocated:
  values, symbols, compiled code, the call stack, the compiler's
  work. Going over it ends the call with "out of memory"; nothing is
  allocated past it, and other packages aren't affected. A file or a
  buffer that wouldn't fit is refused before it is read.
- **Fuel.** Each call from the host gets a number of instructions
  (a billion by default), and builtins burn fuel in proportion to
  their work. Compiling and macro expansion burn it too.
- **The interrupt.** The host can stop a call at any time, from
  another thread, such as when a command takes too long. The VM
  notices within 64 instructions, about a microsecond.
- **Shapes.** Source can nest at most 200 deep, a call written in the
  source takes at most 65,535 arguments and a function at most 65,535
  variables, and data handed to the host nests at most 64 deep.

After any of these, the package is still usable; only the call ended.

## Edit transactions

A package edits a buffer the way ae records edits: as a transaction
with an author, against the version it read.

```scheme
(define (buf) (map-ref caps 'buffer))

;; Put `text` at the start of the buffer.
(define (prepend text)
  (let* ((snapshot (buffer-read (buf)))
         (version (car snapshot)))
    (buffer-edit (buf) version (list (list 0 0 text)))))
```

- `buffer-read` returns `(version text)`.
- `buffer-edit` takes the version the package read and a list of
  changes, each `(start end text)`: replace bytes `start` to `end` of
  that version with `text`. It returns the buffer's new version.
- **All or nothing.** The changes apply together, or not at all: if
  any overlaps another, is out of range or cuts a character, the
  buffer doesn't change.
- **Against the version read.** If the buffer changed since, the edit
  is refused as stale. Reading again and retrying is the package's
  job:

  ```scheme
  (define (append-line text)
    (let retry ((tries 0))
      (let* ((s (buffer-read (buf)))
             (end (string-length (car (cdr s)))))
        (try (buffer-edit (buf) (car s) (list (list end end text)))
             (lambda (e) (if (< tries 3) (retry (+ tries 1)) (raise e)))))))
  ```

- **The author is who holds the capability.** The host records the
  edit as made by the package that holds the capability it went
  through, not by anything the package says. A package that was handed
  a capability by another edits as itself. In ae's history, a package's
  edits are by the package, and the `>(` line's are yours.

One `buffer-edit` is one entry in the buffer's history, however many
changes it carries, and in ae one undo step.
