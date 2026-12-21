# 0025 — The light tier's engine

- **Status:** Proposed. All three spikes have reported. This draft
  recommends ae's own Lisp VM, with the conditions below. The author
  decides.
- **Date:** 2026-12-21. Revised the same day three times:
  - with the Luau spike;
  - with its follow-up (capabilities as objects, a REPL path, tail
    calls);
  - with the Lisp VM spike.

  The first draft proposed Steel with limits and was called "Steel for
  the light tier, with limits". The file keeps that name until this ADR
  is decided, so that ADR 0019's link to it still works.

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
- [`docs/spikes/lisp.md`](../spikes/lisp.md): a small Lisp VM of ae's
  own, in safe Rust with no dependencies. Every test of the other two
  was ported to it. It adds revocation, edits as transactions, and
  live reloading.

All three spikes' tests run in CI (`spikes/steel-spike`,
`spikes/luau-spike`, `spikes/lisp-spike`).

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

## Where this stands

- **Steel is rejected** on the first criterion:
  - its isolation depends on five workarounds around its internals;
  - one allocation can abort ae.

  It is also 7 times slower than Luau, and can't offer its own
  standard library.
- **Luau and ours both pass the first criterion**, on the same tests.
  They pass in different ways:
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

**Recommendation: ae's own Lisp VM**, with the conditions in the draft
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

If the author weighs Luau's maturity and speed above ownership, the
draft for Luau below still holds, unchanged by this spike.

## Draft decision, if ae's own VM is chosen

**The light tier's engine is a small Lisp VM of ae's own, in safe
Rust, grown from `spikes/lisp-spike`.**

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
   catches it.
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
9. **Hot work stays in Rust.** Packages decide and compose. Anything
   that walks a whole buffer is a host function the package calls,
   behind an effect like any other.

   The VM's own speed is worth work: variables no closure captures
   kept on the stack, fuel charged per basic block, the interrupt
   checked at back-edges and calls. That is a goal, not a condition.

**What would reopen it:**

- an isolation flaw that can't be fixed within the design;
- the cost of maintaining the VM and its language turning out higher
  than ae can carry;
- packages needing more computation than host functions can carry,
  after the performance work.

In each case, Luau is the alternative already measured.

## Draft decision, if Luau is chosen

**Luau is the light tier's engine.** Fennel is supported as a source
language, compiled to Luau by the host.

1. **Each light package runs in its own Luau VM**, built as the spike
   builds it:
   - mlua's `luau` feature;
   - the safe standard library, without mlua's default `require`;
   - then sandbox mode, a memory limit, and a sticky interrupt.
2. **Capabilities are objects, given as arguments.** For each effect
   a package declares, the host makes a capability (a userdata) and
   passes it to the package's code; no global holds one. A capability
   crosses to another package only through the host, only if the
   receiver declared the effect, and never wider than the sender held
   it. Code that must hold less authority goes in its own VM, since
   code given `getfenv` or `debug` climbs to its caller.
3. **Every call into a package runs under a time budget**, through an
   interrupt that raises at every safepoint until the host disarms
   it. The memory limit is set per package.
4. **Only plain data crosses between packages**, copied by the host.
   The host never loads anything a package produced in binary mode:
   Luau doesn't verify bytecode.
5. **Third-party packages may run in-process**: every attack either
   failed by construction or was covered by a rule the host keeps in
   one place, and the engine is designed to run untrusted code.
6. **Fennel is compiled by the host, not in the package**, at install
   time, in a throwaway sandboxed VM.
7. **The REPL follows the Luau spike's path**: a line compiled in a VM
   that holds no capability, loaded by the package as source.
8. **Hot work stays in Rust.**
9. **ae builds with `panic = "unwind"`**, which CI checks, and catches
   unwinds where packages meet the host: mlua panics when a value is
   passed to the wrong VM.
10. **The attack tests move into ae's own test suite.**

It would be reopened by a Luau or mlua release that breaks one of the
spike's rules without a replacement, or by a published sandbox escape
in Luau that isn't fixed promptly.

## Alternatives considered

- **Steel.** Rejected, on the evidence of the Steel spike (PR #87) and
  the comparison above. The first draft of this ADR proposed it, with
  only official packages in-process; that draft is in this file's
  history.
- **Luau**, with Fennel. Its draft decision is above. It is the
  alternative if ae shouldn't own a VM.
- **WebAssembly.** Not measured here, and still an option for
  portable, isolated computation: a package's heavy work compiled to
  WASM and run with its own memory and fuel limits, in-process or in a
  helper. It isn't a scripting language for the light tier: no REPL,
  no Lisp, and every package would need a toolchain of its own.

## Consequences

**If ae's own VM is chosen:**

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
- **`spikes/lisp-spike` becomes the starting point**, moved into a
  crate of the workspace when the integration lands.
  `spikes/steel-spike` and `spikes/luau-spike` can go then. Their tests
  have already been ported.

**If Luau is chosen:**

- ae's build needs a C++17 compiler on every platform, and clean
  release builds take about a minute.
- Package authors write Luau, or Fennel compiled to Luau, without
  proper tail calls unless ae adds a compiler pass.
- ae must catch mlua's panics at the boundary, or make them
  impossible in its own API.
- `spikes/luau-spike` becomes the starting point; the other two
  spikes can go.

## What other ADRs will need once this is accepted

Not changed yet. Once this ADR is decided, whichever engine it picks:

- **[0002](0002-licenca-mpl.md)** (MPL-2.0, superseded by 0012): it
  says ae would depend on Steel under MPL-2.0. Steel is MIT OR
  Apache-2.0, and wasn't adopted. As a superseded ADR it only needs a
  note pointing here.
- **[0007](0007-configuracao-em-camadas.md)**: the programmable layer
  is "Steel", with `init.scm` (§1, §5, §6, "Fora de escopo"). Name the
  chosen engine and its init file. With ae's own Lisp, `init.scm`
  can stay. §6's third condition (a command gets only the functions
  of its declared effects) becomes "only the capabilities of its
  declared effects, as values".
- **[0012](0012-licenca-gpl.md)**: §2's example of in-process code is
  "um script Steel". Make it the light tier's engine. For Luau, add
  that C++ linked into ae (Luau, MIT) counts as in-process like any
  crate. `deny.toml` needs no change either way.
- **[0013](0013-linha-de-comando.md)**: §6 reserves `(` for "Lisp/Steel"
  expressions and shows "avaliar expressões chega com o Steel". Point it
  at the chosen REPL path.
- **[0014](0014-linha-de-comando-direta.md)**: §3's table names the `(`
  submode `Steel`, and "Consequências" lists
  `CommandLineMode::Steel`. Rename both after the engine, or to
  something neutral like `Eval`. The code follows:
  `CommandLineMode::Steel` in `crates/ae/src/command_line.rs`, the
  catalog key `command-line-steel-not-implemented` in `en.ftl` and
  `pt-BR.ftl`, and a comment in `crates/ae-commands/src/commands.rs`.
- **[0019](0019-platform-of-pieces.md)**: the status, §1 ("light
  packages in Steel"), §3's heading and its last line ("arrives with
  Steel in phase 6") name Steel. Its "Related decisions" line about
  this ADR describes the Steel draft (third-party packages in the
  heavy tier) and links to this file by its current name. §2's
  "invisible by construction" can cite capabilities as values. If this
  file is renamed once decided, that link changes with it.
