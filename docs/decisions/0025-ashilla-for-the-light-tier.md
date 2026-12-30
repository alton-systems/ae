# 0025 — The light tier's engine: Ashilla, ae's own Lisp VM

- **Status:** Accepted (2026-12-21).
- **Date:** 2026-12-21. Drafted, revised three times and decided the
  same day:
  - the first draft proposed Steel with limits, as "Steel for the
    light tier, with limits";
  - it was revised with the Luau spike;
  - then with that spike's follow-up (capabilities as objects, a REPL
    path, tail calls);
  - then with the Lisp VM spike, which it recommended;
  - the author accepted that recommendation.

  Until it was accepted, the file was
  `0025-steel-for-the-light-tier.md`.

## Context

The platform of pieces ([ADR 0019](0019-platform-of-pieces.md)) has
two tiers of packages. Light packages run inside ae, and heavy
packages run as separate processes. The provisional direction
(16/12/2026) set three conditions:

- capabilities are the only boundary, and the runtime enforces them;
  hiding functions doesn't count;
- nothing runs or gains authority without authorization;
- heavy things run as separate processes.

The fallback was **plan B**: if the engine can't isolate packages,
third-party packages go to the heavy tier, where the operating system
isolates them.

ADR 0019 assumed the light tier would be Steel. Three spikes have asked
the same questions of three engines. Each used the same model (a host,
one engine per package, A with no effects, B with `fs.read`), the same
attacks, the same runaway code and the same 10,000-line minimap:

- [`docs/spikes/steel.md`](../spikes/steel.md): `steel-core` 0.8.3
  (PR #87);
- [`docs/spikes/luau.md`](../spikes/luau.md): Luau 0.748 through mlua
  0.12.3, with Fennel 1.6.1 on top (PR #88), plus capabilities as
  objects, a REPL inside ae, and tail calls;
- [`docs/spikes/lisp.md`](https://github.com/alton-systems/ashilla/blob/main/docs/report.md): a small Lisp VM of ae's
  own, in safe Rust with no dependencies. Every test of the other two
  was ported to it. It adds revocation, edits as transactions, and
  live reloading.

The Steel and Luau spikes' code was removed once the decision was
taken (2026-12-21). Every one of their tests has a counterpart in
`spikes/lisp-spike`, whose tests run in CI; `lisp.md` maps each one.
Their reports stay as the record.

| | Steel | Luau | Ours |
|---|---|---|---|
| **1. Isolation** | partly. Every engine Steel offers leaks: `new_sandboxed` can start processes, `defmacro` runs in a kernel with full authority, `require` reads and leaks files, builtin modules are shared and writable across engines. Holds only with five host rules, each working around a Steel internal | yes. Most attacks are stopped by construction. Four host rules: remove mlua's default `require`, turn on sandbox mode, copy only plain data, give capabilities as arguments | yes. Every attack is stopped by construction. No name reaches files, processes or the engine; there is no module loader and no bytecode. One heap and one base library per engine. The host's part is the design itself (one `Host::invoke` for every effect, `transfer` and `delegate`), with no rule about the VM's internals |
| Capabilities as objects | not tested | can't be forged or widened; a boundary between VMs | can't be forged, opened or widened; a probe of every base procedure finds none leaking from a closure |
| Climbing to the caller's authority in one engine | not tested | **yes**, for code given `getfenv` or `debug` | **no way to**: nothing opens a closure or reaches the calling frame |
| Revocation | not tested | not tested | yes, cascading to what was narrowed or delegated from it; every use, allowed or refused, is in the host's record |
| Package panics the host | yes | none found, but a value passed to the wrong VM panics in mlua | none found in the tests or in about 17 million fuzzed inputs; values passed to the wrong package are an error |
| Compile-time code | `defmacro`: more authority than the package | none in Luau; Fennel's macros run in the package's VM | none: `syntax-rules` templates; expansion burns fuel |
| Unprotectable in-process | a VM bug (97k lines of Rust, 252 `unsafe` sites); one huge allocation aborts ae | a VM bug (63k lines of C++, plus mlua's `unsafe`); designed for, and attacked at scale as, a sandbox | a logic bug in about 4,000 lines of safe Rust (no `unsafe`), new and attacked only by its spike. Two holes in its memory accounting were found while writing the report, and fixed |
| **2. Runaways** | partly. Loops interrupted (about 27 µs). No recursion or memory limit; a huge allocation aborts | yes, once the host makes mlua's one-shot interrupt sticky. Stack limit and per-VM memory limit built in | yes. The interrupt is checked at every instruction (16–24 µs) and stays on until the host clears it; nothing catches it. Fuel per instruction and per builtin's work. Memory charged before allocating; recursion bounded by the same budget |
| One long builtin | not interruptible | not interruptible, bounded by memory | charged before it runs, in proportion to its work; one that doesn't fit doesn't start |
| **3. Cost: one engine** | 1.4 ms, 3.1 MiB | 0.14–0.25 ms, 0.45 MiB | 0.04–0.08 ms, 0.02 MiB |
| Ten packages | 12.7 ms, 30.7 MiB | 0.75–1.9 ms, 4.7 MiB | 0.3–0.6 ms, 0.20 MiB |
| Call and return | 0.12–0.17 µs | 0.07–0.37 µs | 0.15–0.20 µs |
| Minimap of 10,000 lines (Rust: about 1.2 ms) | 161 ms (130×) | 21.6 ms (19×) | 180 ms (150×) |
| Build | 69 crates, pure Rust, 30 s clean release | 6 crates and a C++17 compiler, 57 s clean release | no dependencies, 1.3 s clean release |
| Language for package authors | a Scheme without Steel's standard library | Luau (typed, gradual); a Lisp through Fennel | a small Scheme of ae's own: integers, strings, symbols, lists, vectors, maps, hygienic macros. No floats yet |
| Live programming | not tested | Fennel lines compiled in a VM with no capability: 0.1 ms a line, 16 ms to start | native: a line is a new version of the module, 0.025 ms. Reload keeps state and swaps only a version that loaded completely |
| Edits as transactions | not tested | not tested | the author comes from the capability, the base version is checked, all or nothing |
| Tail calls | proper | none: about 20,000 frames | proper, self and mutual, at any depth; about 100–120 ns a step |

## How the engines are judged

1. **Security is eliminatory.** An engine that can't isolate packages
   or hold them to their limits is out, whatever else it offers.
   Speed can't buy back an isolation failure, and nor can a nicer
   language or an easier build.
2. **The language should be free to express programs; the runtime must
   be strict about what those programs can do.** Authority comes only
   from capabilities the host gives, every effect passes one place, and
   the limits are the runtime's, not the program's goodwill.
3. Among engines that pass, the choice weighs:
   - what it costs ae to own and maintain;
   - how well it carries ae's own semantics (capabilities, authorship,
     versions, live reload);
   - the cost measured in question 3.

## Why ae's own VM

- **Steel was rejected** on the first criterion:
  - its isolation depends on five workarounds around its internals;
  - one allocation can abort ae.

  It is also 7 times slower than Luau, and can't offer its own
  standard library.
- **Luau and ours both passed the first criterion**, on the same tests.
  They passed in different ways:
  - **Luau has the stronger track record.** It is a mature VM, designed
    as a sandbox and attacked at scale.

    Inside one VM, code given `getfenv` or `debug` climbs to its caller.
    Four host rules and a sticky interrupt are needed around it.
  - **Ours has the stronger model.** In ours:
    - capabilities, revocation, the host's record, fuel inside
      builtins, memory charged before allocation and an interrupt
      nothing catches are all part of the design;
    - there is nothing to climb with;
    - its whole trusted base is 4,000 lines of safe Rust.

    But it is new. The two holes found in its own accounting show that
    its limits need the scrutiny a mature VM has already had.
- **On the third criterion they split.**
  - **Luau is 8 times faster** on the minimap, and its VM is
    maintained upstream; ae keeps only the host rules around it.
  - **Ours starts faster and is lighter** (0.02 MiB a package against
    0.45). Its build needs no C++ compiler and takes seconds. It is a
    Lisp with proper tail calls, and carries transactions, authorship
    and live reload natively.
  - **But ae has to own a language and a VM**, and its speed needs
    work.

**ae's own Lisp VM was chosen**, with the conditions in the decision
below.

- **It meets the first criterion by construction, not by host rules.**
  It also closes the one hole the Luau spike left open: climbing to the
  caller's authority inside an engine.
- **Its weakness, speed, is the one the platform already plans
  around.** Packages decide and compose; hot work stays in Rust behind
  host functions (ADR 0019).
- **Its other weakness, immaturity, is handled by the conditions.**
  Third-party packages don't run in it in-process until it has had the
  scrutiny below; until then they go to the heavy tier (plan B).

## Decision

**The light tier's engine is a small Lisp VM of ae's own, in safe
Rust, grown from `spikes/lisp-spike`. The language is Ashilla.**

1. **Each light package runs in its own engine:**
   - its own heap, symbols and base library;
   - its own budgets of fuel and memory;
   - an interrupt that stays on until the host clears it.
2. **Capabilities are values only the host makes.**
   - For each effect a package declares (ADR 0019 §2), the host makes a
     record and passes the package a capability for it, in the `caps`
     its code receives. No global holds one.
   - The host may narrow one before granting it.
   - One crosses to another package only through `delegate`: only if
     the receiver declared the effect, never wider than the sender
     held it.
   - The host can revoke any record, and with it everything derived
     from it.
   - Every effect goes through one host function, which checks the
     holder, the record's chain and the request. It records the use,
     allowed or refused.
3. **The runtime enforces the limits:**
   - fuel for each instruction and for each builtin's work, charged
     before the work;
   - memory charged before every allocation, temporary memory and
     compiled code included;
   - recursion bounded by the same budget;
   - every call into a package runs under a time budget, through the
     interrupt.

   Running out of any of them ends the call. Nothing in the language
   catches it. A panic in the VM is a bug, not a limit: the host
   catches it where the package meets the host, so it ends that call
   and not ae. ae therefore keeps `panic = "unwind"`, which CI
   checks.
4. **Modules are immutable once loaded.** The host makes new versions:
   - adding to the current one, or replacing it;
   - swapped in only if they load completely.

   A package's state lives apart, in the map every version receives,
   and survives reloads.
5. **Edits are transactions.** An edit names the version it read. The
   host applies all of it or none, and refuses a stale one. The author
   recorded in the history (ADR 0005) is the package that holds the
   capability, never a name the package supplies.
6. **The REPL compiles a line with the package's own compiler** as a
   new version of its module. The line runs under the line's budgets,
   with exactly the package's authority. Macros are `syntax-rules`
   templates, so expanding them runs no code.
7. **The base library is part of the security surface.** Every builtin
   is charged for fuel and memory in proportion to its work, and is
   reviewed like a host function. The language stays small: growing it
   takes an ADR.
8. **Third-party packages run in-process only after four things:**
   - every structure that grows with what a package does is audited,
     and CI checks the budget against a real allocator, not against
     itself;
   - the reader and evaluator fuzz targets run continuously;
   - the attack, capability and limit tests are part of ae's own test
     suite;
   - someone outside the project reviews the isolation.

   Until then, ae's own packages run in-process and third-party
   packages go to the heavy tier.

   **Progress (2026-12-21).** Two parts are begun, and none is met:
   - The accounting is closed by construction for objects, symbols,
     compiled code, frames and the capability list: one gate in the
     heap charges them, and any other way fails to compile
     ([`lisp.md`](https://github.com/alton-systems/ashilla/blob/main/docs/report.md), "The accounting, closed by
     construction").
   - The real-heap check runs in CI as a test, with a stated
     tolerance.

   **Progress (2026-12-21, phase 6a).** The value stack, the globals
   table and the compiler's working memory are closed by construction
   too, the same way: working memory is a charged buffer only the heap
   makes, and the other ways fail to compile. Builtins' temporaries
   can't be closed by types, since nothing in Rust denies a module the
   allocator; they stay a rule, kept by a test that reads the builtins'
   source and one that measures the real heap at its peak
   ([`lisp.md`](https://github.com/alton-systems/ashilla/blob/main/docs/report.md), "Working memory").

   Still open:
   - the audit of the accounting itself: closing it is not auditing it;
   - continuous fuzzing;
   - the tests in ae's own suite. Since phase 6a, part 1, the attack
     tests run in ae's workspace with the `ashilla` crate. Since part
     2, ae's own tests cover the embedding: edits journaled with their
     author and undoable, stale and read-only edits refused, a read
     outside the project refused through the approval flow, a runaway
     line stopped;
   - the outside review.

   Third-party packages still go to the heavy tier.
9. **Hot work stays in Rust.** Packages decide and compose. Anything
   that walks a whole buffer is a host function the package calls,
   behind an effect like any other.

   The VM's own speed is worth work: variables no closure captures
   kept on the stack, fuel charged per basic block, the interrupt
   checked at back-edges and calls. That is a goal, not a condition.

   **Progress (2026-12-21, phase 6a).** Variables live in a window of
   the value stack, captured ones through Lua-style upvalues, so a call
   allocates nothing; fuel and the interrupt are checked once per 64
   instructions. The minimap went from 184 to 88 ms, and an interrupt
   still lands in about a microsecond ([`lisp.md`](https://github.com/alton-systems/ashilla/blob/main/docs/report.md),
   "The two costs, attacked").

**Progress (2026-12-21, phase 6a, part 2).** ae embeds Ashilla.
Ashilla's host keeps the records and the log, and ae lends it a backend
for each call (`Host::lend`, the `Effects` trait): ae approves each use
by its own permissions by effect (`fs.read` is `read-file`,
`buffer.edit` is `write-buffer`), performs it on its own buffers, and
journals each edit with its author (`crates/ae/src/ashilla_host.rs`).
The `>(` line evaluates in an engine of the user's session, whose edits
are the user's; the notice that the amendments below put in ADRs 0013
and 0014 (`command-line-ashilla-not-implemented`) is gone, and `(` at
the start of the empty palette opens that line.

**Progress (2026-12-21, phase 6a, part 2b).** `init.ashl` loads on
first need from the user's configuration directory, in an engine of its
own; its commands are data (`commands`), enter the catalog through a
generic `CommandTarget::Host` in ae-keys, and hold only the
capabilities of the effects they declare, granted for one run. `,`
evaluates in `.ashl` buffers and `*scratch*`, in the session's engine;
`Alt+y` and the terminal's paste reach every text line, and several
expressions pasted into `>(` evaluate in order.

**Progress (2026-12-21, phase 6a, part 3).** The first official
package, `lines`, ships inside ae with its `package.toml` and loads on
first use: `move-line-down` and `move-line-up` left ae's Rust for
Ashilla, with the same keys, behaviour and tests (see the amendment
below on `buffer-selections`).

### The name

The language is **Ashilla**: "the Ashilla programming language".

- The crate, and later its repository, is `ashilla`. Like zigen, it is
  a piece with a name of its own, not an `ae-` part of the core
  ([ADR 0024](0024-the-name.md)).
- Source files end in **`.ashl`**. Not `.ash`, which belongs to the ash
  shell. A package's init file is `init.ashl`.
- The VM stays in `spikes/lisp-spike` until phase 6a moves it into the
  workspace as the `ashilla` crate, in a PR of its own.

  **Done (2026-12-21):** phase 6a, part 1, moved it to
  `crates/ashilla`. The base library's source is `src/prelude.ashl`.

**What would reopen it:**

- an isolation flaw that can't be fixed within the design;
- the cost of maintaining the VM and its language turning out higher
  than ae can carry;
- packages needing more computation than host functions can carry,
  after the performance work.

In each case, Luau is the alternative already measured.

## Alternatives considered

- **Steel.** Rejected, on the evidence of the Steel spike (PR #87) and
  the comparison above. The first draft of this ADR proposed it, with
  only official packages in-process; that draft is in this file's
  history.
- **Luau**, with Fennel compiled to Luau by the host. It passed the
  first criterion and is 8 times faster on the minimap. Its draft
  decision is in this file's history (PR #89): one Luau VM per
  package, with mlua's default `require` removed, sandbox mode, a
  memory limit and a sticky interrupt; capabilities as userdata given
  as arguments; only plain data crossing between packages; no binary
  chunks; ae built with `panic = "unwind"` to catch mlua's panics; and
  a C++17 compiler on every platform. It was not chosen because its
  isolation inside one VM depends on host rules (code given `getfenv`
  or `debug` climbs to its caller), and because ae's own semantics
  (capabilities, revocation, authorship, live reload) would live
  around it rather than in it. It stays the alternative already
  measured if this decision is reopened.
- **WebAssembly.** Not measured here, and still an option for
  portable, isolated computation: a package's heavy work compiled to
  WASM and run with its own memory and fuel limits, in-process or in a
  helper. It isn't a scripting language for the light tier: no REPL,
  no Lisp, and every package would need a toolchain of its own.

## Consequences

- **ae owns a language.** That means:
  - its documentation;
  - its error messages, which need source positions;
  - its standard library;
  - its performance.

  None of it comes from upstream, and every addition is part of the
  security surface.
- **The build stays pure Rust**, with no new dependency and no C or
  C++ compiler, on every platform ae supports.
- **The "Lisp embutido" of the original roadmap** (ADR 0006, ADR 0007
  §6) becomes this Lisp, with proper tail calls and hygienic macros.
- **Third-party packages wait for the scrutiny in item 8** before
  running in-process. Until then they go to the heavy tier.
- **`spikes/lisp-spike` becomes the starting point**, moved into the
  workspace as the `ashilla` crate in phase 6a.
- **`spikes/steel-spike` and `spikes/luau-spike` are gone**, with the
  vendored Fennel. Their tests were ported first; their reports stay.
  `Cargo.lock` lost their 76 packages, and nothing in the build
  compiles C++ any more.

## Other ADRs amended (2026-12-21)

Each got a dated amendment; their text is otherwise unchanged.

- **[0002](0002-licenca-mpl.md)** (MPL-2.0, superseded by 0012): Steel
  was never adopted, and wasn't MPL-2.0; the embedded Lisp is Ashilla,
  under ae's licence.
- **[0007](0007-configuracao-em-camadas.md)**: the programmable layer
  is Ashilla, its init file `init.ashl`. §6's third condition becomes
  "only the capabilities of its declared effects, as values".
- **[0012](0012-licenca-gpl.md)**: §2's example of in-process code is
  an Ashilla script. `deny.toml` needs no change.
- **[0013](0013-linha-de-comando.md)**: `(` is reserved for Ashilla,
  and the notice says "evaluating expressions is coming with Ashilla".
- **[0014](0014-linha-de-comando-direta.md)**: the `(` submode is
  `Ashilla`. The code follows: `CommandLineMode::Ashilla` in
  `crates/ae/src/command_line.rs`, the catalog key
  `command-line-ashilla-not-implemented` in `en.ftl` and `pt-BR.ftl`,
  and a comment in `crates/ae-commands/src/commands.rs`. The zigen
  specification's mention of the notice follows too.
- **[0019](0019-platform-of-pieces.md)**: light packages are in
  Ashilla; §2 is made concrete by capabilities as values; the
  "Related decisions" line, which describes this ADR's first draft, is
  put in context.

## Amendment (2026-12-21): reads on the buffer capability

The first official package, `lines` (`move-line-down` and
`move-line-up`, which were ae's own Rust), acts where the cursors are,
so a package needs to see them and to say where they land.

- **`(buffer-selections cap)`** returns `(version selections)`: the
  buffer's selections in that version, each `(anchor head)` as byte
  offsets, the primary first and the rest in text order. A cursor with
  nothing selected has its anchor at its head. In ae they are the
  active window's, for its buffer; any other buffer gives the one place
  its cursor was left.
- **`buffer-edit` may take a fourth argument**: where the selections
  land, in the same shape, as offsets into the new version. It is
  part of the same transaction: checked with it (in range, on a
  character boundary), and refused with it. ae records the cursors as
  they were in the undo step, so undo brings them back.

**It is a read on the buffer capability the package already holds, not
a new effect, and it grants no authority beyond it.** The host checks
it exactly as it checks `buffer-read`: the holder, the record's chain
(so a revoked capability can't read selections), the approval of the
capability's own effect, and a logged use (`buffer-selections`).
Placing selections is possible only inside an edit that the capability
already allowed, and only for the active window's buffer. Selections
say nothing about another buffer, a file, or the user that the buffer
capability didn't already let the package read: where the cursors are
in the text it can read and edit.

`docs/ashilla.md` ("Edit transactions", "Packages") describes both, and
the manifest of an official package.

### Added 2026-12-22: line reads, and a range of the text

`lines` read the whole buffer on every key: in a 200,000-line file a
move took 1.4 s. These reads let it read only the lines it moves; ae
answers them from the rope's own index of lines.

- **`(buffer-line-count cap)`** returns `(version count)`.
- **`(buffer-line-of cap at)`** returns `(version line)`: the line, from
  0, byte `at` is in.
- **`(buffer-line cap line)`** returns `(version start content-end
  end)`: where the line starts, where its content ends before its
  break (`"\n"` or `"\r\n"`), and where it ends after it.
- **`(buffer-read cap start end)`**: `buffer-read` may take a byte range,
  and returns only that part of the text.

Like `buffer-selections`, **they are reads on the buffer capability the
package already holds, not a new effect, and grant no authority beyond
it**: each is checked, approved and logged as `buffer-read` is (as
`buffer-line-count`, `buffer-line-of`, `buffer-line` and `buffer-read`),
and each tells the package only about text `buffer-read` already let
it read whole. A backend without an index answers them by scanning the
text (`ashilla::answer_lines`), with the same answers.

Two changes in the host came with them. The watchdog that enforces a
call's time budget is one thread per engine, armed and stopped under a
lock, instead of a thread spawned for every call: that thread was most
of what a short command cost. And the host keeps the newest 10,000
events of its log, not all of them; ae doesn't read the log, and a long
session of commands made it grow without end.

## Amendment (2026-12-22): Ashilla never depends on ae

The `ashilla` crate depends on nothing of ae, and never will: not on
`ae`, nor on any `ae-*` crate, in its dependencies, dev-dependencies or
build-dependencies, nor in its fuzz crate. Everything that belongs to
the editor (its buffers and their history, who wrote what, its
permission policy and decision log) comes in through the host: the
editor lends its `Effects` for a call, and approves and performs each
use. ae's side of that is `crates/ae/src/ashilla_host.rs`.

The host's own in-memory files and buffers stay in the crate. They are
what a program with no buffers of its own, and the crate's tests, use
when nothing is lent, and they know nothing of ae.

When this was checked, nothing in the crate depended on ae, and no code
assumed it. A few comments described the crate as ae's ("the host: ae's
core in miniature"), and now describe it as any host's.

CI enforces the rule: `.github/scripts/check-ashilla-independence.py`
walks every dependency Cargo resolves for `ashilla`, however indirect,
and the fuzz crate's own, and fails on any package named `ae` or
`ae-*`. It runs in the `ashilla-independence` job.

## Amendment (2026-12-22): Ashilla is MPL-2.0

**The `ashilla` crate moves from GPL-3.0-or-later to MPL-2.0.** The
author, its only copyright holder, decided it on 2026-12-21. ae and its
packages, the official ones in `crates/ae/packages/` included, stay
GPL-3.0-or-later (ADR 0012).

Why:

- **Any program may embed Ashilla**, a closed one too: MPL-2.0 is a
  file-level copyleft, so it covers Ashilla's own files and not the
  program around them.
- **Changes to Ashilla's own files must be published**, so a security
  fix to the VM, the host or the capabilities stays open, whoever makes
  it. A permissive licence wouldn't ask for that.
- **It is compatible with ae's GPL-3.0**: MPL-2.0 §3.3 lets it be
  combined into a larger work under the GPL, and the crate's files
  don't carry the "Incompatible With Secondary Licenses" notice. ae
  keeps embedding it in-process, as ADR 0012 §2 requires.
- **It has a patent grant** (§2.1), as GPL-3.0 does.

What changed with it:

- every file in `crates/ashilla` (source, tests, benches, fuzz
  targets, the prelude, its manifests) starts with an
  `SPDX-License-Identifier: MPL-2.0` line, and new ones must;
- `license = "MPL-2.0"` in `crates/ashilla/Cargo.toml` and its fuzz
  crate, and the licence's text in `crates/ashilla/LICENSE`;
- `cargo deny` already allowed MPL-2.0 (helix-core's and nucleo's);
- `.github/scripts/check-spdx.py`, in CI's `spdx` job, checks the
  crate's headers and manifests, and that every other crate declares
  GPL-3.0-or-later, as any SPDX header outside the crate must.

## Amendment (2026-12-22): opening buffers

Decision 7 asks for an ADR to grow the language. ADR 0026 §2 ("Where
things open") decided this one, for a package that has something to
show: an outline, a report.

- **`(buffer-open cap name text)`** shows `text` in the read-only buffer
  `*name*`: a new one, or the one the same package opened before,
  brought up to date. It returns nothing.
- **It is a new effect, `buffer.open`**, with a capability of its own.
  `buffer.edit` reaches one buffer the host chose; this one makes
  buffers, so holding either gives nothing of the other. For permission
  it is ae's `write-buffer`, which needs no approval: it changes no file
  and nothing you wrote.
- **The capability reaches only the holder's own buffers.** A name is
  lowercase letters, digits and dashes, so never a path; the names of
  ae's own buffers are refused, open or not; and so is a buffer another
  package opened. The host checks and logs each use like any other.
- **It says what, never where.** The function takes no place. The window
  rules decide: yours, then what the package suggests in `package.toml`
  for the buffer named after it, then the built-in ones.
- **It has limits.** ae's copy of the text is outside the package's
  memory budget (decision 8, "every structure that grows with what a
  package does"), so an engine has at most 8 buffers open, with at most
  8 MiB of text each. The builtin burns fuel in proportion to the text.

The buffers open once the call is over, since ae's own state is lent
while it runs. In ae, the `>(` line and `init.ashl` may use it too, each
as a package of its own. In the `ashilla` crate it is one more method of
`Effects`, for any host: what a name may be, and the limits, are the
editor's.

## Amendment (2026-12-30): Ashilla has its own repository

**Ashilla lives in [alton-systems/ashilla](https://github.com/alton-systems/ashilla).**
ae takes it as a git dependency, pinned to a commit of its `main`
(`crates/ae/Cargo.toml`), and `crates/ashilla` is gone from here. "The
name", above, said it would come.

Why:

- **It is a piece for any program** (ADR 0024, and the amendment on
  MPL-2.0). In its own repository its licence is the whole repository's,
  and one can read, build and embed it without ae.
- **Its rule is now its shape.** It can't depend on ae by accident: its
  `cargo deny` refuses any dependency, which is stricter than the check
  that was here.
- **Its scrutiny has a place of its own** (decision 8): the attacks, the
  limits, the memory accounting and the cost bench run in its CI, and
  libFuzzer runs on the reader and the evaluator every night, which ae's
  CI never did. The condition on continuous fuzzing is begun by that.
  Decision 8 is otherwise as it was: third-party packages still go to the
  heavy tier.

What moved, with its whole history, from its first commit in
`spikes/lisp-spike` through `crates/ashilla`: the crate, its tests, bench
and fuzz targets; the language's guide, now
[`docs/language.md`](https://github.com/alton-systems/ashilla/blob/main/docs/language.md);
and the spike's report, `docs/spikes/lisp.md`, now
[`docs/report.md`](https://github.com/alton-systems/ashilla/blob/main/docs/report.md).
Paths in this ADR that start with `crates/ashilla/` are relative to that
repository's root now.

What stayed: ae as a host (`crates/ae/src/ashilla_host.rs`,
`docs/ashilla.md`), the official packages, the check that ae unwinds on
panic (decision 3), and this ADR, which still decides how the language
grows (decision 7).

What it costs: a change that reaches both takes two pull requests, the
language's first (`CONTRIBUTING.md`, "Changing Ashilla"). It supersedes,
in the amendments of 2026-12-22, the `ashilla-independence` job and its
script, and the part of `check-spdx.py` about the crate: both are now
that repository's CI.

## Amendment (2026-12-30): exact rationals

Decision 7 asks for an ADR to grow the language. This adds a kind of
value: **a number may be an exact rational.** airsteel's scores will be
written in Ashilla (`.airs`), and they are full of numbers such as a gain
of `0.53`, which was read as a symbol.

- **`0.53` is 53/100, exactly**, and `1/3` is itself. A rational is kept
  in lowest terms, and one equal to an integer is that integer.
- **There is still no floating point.** Nothing is rounded, so the same
  source gives the same numbers on every machine, and `(+ 0.1 0.2)` is
  `0.3`.
- **The numerator and the denominator are 64-bit each.** A result that
  doesn't fit is an error, as for integers. It never becomes an
  approximation, as in Raku, nor grows without limit, as in Common Lisp:
  a number that grows would be one more thing to charge.
- **The arithmetic and the comparisons take both kinds**, mixed.
  `quotient`, `remainder` and `modulo` do too, and that is how an integer
  is had from a rational. Bits, indexes and lengths still ask for
  integers.
- **Two new builtins, both pure:**
  - `/`, which is exact for integers too: `(/ 1 2)` is `1/2`. It didn't
    exist before, so no package changes meaning;
  - `number->decimal`, which gives `"0.53"`, or `#f` for a number whose
    decimal never ends. `repr` and `number->string` give `"53/100"`.

**It gives no authority.** A rational is plain data: it crosses between
packages as an integer does, and is refused where a capability is asked
for. It is an object of the heap, charged 64 bytes before it is made, and
each operation on one burns fuel for finding a common divisor.

What it changes for source that exists: a token like `1/2` or `0.5` was a
symbol, and is now a number. No package of ae's has one.

What was left out: floats, numbers of any size, exponents (`1e3`), and
`floor`, `round`, `numerator` and `denominator`, which nothing needs yet.

How other languages do it, what they regret, and the measurements are in
[the pull request that builds it](https://github.com/alton-systems/ashilla/pull/3). ae's
pin doesn't move with this amendment. When it does, `docs/ashilla.md` here
needs a look: a host now gets one more kind of `Data`.

## Amendment (2026-12-30): a value knows where it was written

**A string or a number read from source keeps its place there**, a byte
range, and the host can ask for it. airsteel's studio goes from a word of a
score to its notes and back
([its decision 13](https://github.com/alton-systems/airsteel/blob/main/docs/decisions/0004-score-language.md)),
and for that its front needs the place of each string it receives, through a
`define` too.

- **The value carries it.** `define`, `let`, a call or a list pass the same
  value on, with its place. What is computed has none, even when it is equal
  to something written: `(string-append "a")`, `(+ 1)`. Nor has what
  `eval-in` reads, what the host passes in, or a key of a map.
- **Two functions for the host.** `Package::place` gives the place of the
  value at a position in the last result, and `Package::error_place` that of
  the value the last error is about. A place says which of the package's
  sources it is in, since a definition or the state outlives a reload.
- **`Data`, `Error` and the messages are as they were.** A host that doesn't
  ask sees no difference.

**It gives no authority, and the language doesn't grow.** There is no new
builtin, form or kind of value. A program can't see a place or make one, and
equality ignores it: two equal values are equal wherever they were written.

**It takes no memory of its own to charge.** The place fits in bytes that a
value and an object already had free. There is no table beside the heap, to
collect or to grow at each reload. Two things do take a little: source being
compiled, whose data is larger and is charged as such; and the last result,
which stays in the package, charged, until the next call.

What was left out: places for symbols, lists and calls, so an error still
doesn't say which call failed; and places for errors of syntax or
compilation.

How other languages do it, what they regret, and the measurements are in
[the pull request that builds it](https://github.com/alton-systems/ashilla/pull/4). ae's pin doesn't move with
this amendment.

## Amendment (2026-12-30): what crosses to the host is charged

**The copy of a result is charged to the package that returns it**, in
memory and in fuel, as it is made. If it doesn't fit in what the package has
left, the call ends with "out of memory" or "out of fuel".

The host gets plain data, a tree, so a part the package shares is copied once
for each place it is in. A list that holds another twice, 22 times over, was
charged 25 KB and became 4 million items for the host, in 0.9 s, and each
doubling doubled that. It was a way around decision 3: neither
the budget, the fuel nor the interrupt stopped it.

- **The limit is the budget the package already has**, not a new number. The
  charge is given back when the copy is handed over: from then on it is the
  host's.
- **There is no new kind of error**, and what a host receives has the same
  shape.
- **A result can be smaller than before.** It and its copy have to fit
  together: at the default 64 MiB, a flat vector of 1.4 million numbers, or
  a list of 700,000.

Not chosen: keeping the sharing in what the host gets, since the host's own
walk of it would still visit every copy; and handing out references to the
package's objects, as Lua and Guile do, since every host would then manage
how long they live.

How other languages do it and the measurements are in
[the pull request that builds it](https://github.com/alton-systems/ashilla/pull/5). ae's pin doesn't move with this
amendment, so ae doesn't have the fix until it does.

## Amendment (2026-12-30): constructors from the host

**A host can give a package constructors**: procedures it names, each with
the number of arguments it takes. A call runs none of the host's code. The VM
writes it down as a new kind of value, and the host reads it in the result.

airsteel's front had to fake this. Its `bars`, `times`, `transpose` and
`track` were Ashilla code that kept records in `state`, so a score could
forge a pattern, change one, or erase a track.

- **The value is opaque and immutable.** It holds the constructor's name, the
  arguments and a serial number from the VM. A program can pass it around. It
  can't open it, change it, or make one without calling the constructor.
  Two calls never give equal values.
- **It crosses to the host as `Data::Made`**, charged like any copy, and the
  place of an argument can be asked for. It doesn't enter a package, neither
  another nor its own.
- **`eval-in` doesn't show constructors.** Code there still sees the base
  library and what it is given.
- **It is charged as a vector of its arguments**, before it is made, and burns
  a unit of fuel for each.
- **The host can ask which calls the last run made**, with the serial number
  and the place of each, whether or not the value was returned. So it can
  point at a track that a score made and lost. It is the first place kept for
  a call. One that a macro makes is at the macro's use. The program sees
  nothing of this.
- **That record is charged too**, 16 bytes a call, before it grows, and given
  back at the next call from the host. A program that makes values for ever
  ends out of memory, even if it keeps none.

**It gives no authority**, and decision 9 is unchanged: no host function runs,
so there is none that isn't behind an effect. There is no new syntax and no
new builtin.

What it can't do: give the program an answer, or refuse a wrong argument when
it is called. Only the number of arguments is checked there, so `try` doesn't
catch the rest.

Not chosen: pure functions of the host's, which Ashilla can't check for being
pure or for the memory they declare; and one gate through a capability, where
even a pattern would need one. They are compared in
[the survey](https://github.com/alton-systems/ashilla/blob/main/docs/research/host-functions.md),
and the code is in
[its pull request](https://github.com/alton-systems/ashilla/pull/7). ae's pin
doesn't move with this amendment. When it does, a host gets one more kind of `Data`.
