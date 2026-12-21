# 0025 — The light tier's engine

- **Status:** Proposed. Not decided until a third spike, a small Lisp
  VM of ae's own in safe Rust, has answered the same questions (see
  "Alternatives considered").
- **Date:** 2026-12-21. Revised the same day with the Luau spike, and
  again with its follow-up (capabilities as objects, a REPL path, tail
  calls). The first draft proposed Steel with limits and was called
  "Steel for the light tier, with limits"; the file keeps that name
  until this ADR is decided, so that ADR 0019's link to it still works.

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

ADR 0019 assumed the light tier would be Steel. Two spikes have asked
the same three questions of two engines, with the same model (a host,
one engine per package, A with no effects, B with `fs.read`), the same
attacks, the same runaway code and the same 10,000-line minimap:

- [`docs/spikes/steel.md`](../spikes/steel.md): `steel-core` 0.8.3
  (PR #87);
- [`docs/spikes/luau.md`](../spikes/luau.md): Luau 0.748 through mlua
  0.12.3, with Fennel 1.6.1 on top. Its follow-up also covers
  capabilities as objects, a REPL inside ae, and tail calls.

Both spikes' tests run in CI (`spikes/steel-spike`,
`spikes/luau-spike`).

| | Steel | Luau |
|---|---|---|
| **1. Isolation** | partly. Every engine Steel offers leaks: `new_sandboxed` can start processes, `defmacro` runs in a kernel with full authority, `require` reads and leaks files, builtin modules are shared and writable across engines. Holds only with five host rules, each working around a Steel internal | yes. Most attacks are stopped by construction: no file or process functions, read-only builtins in sandbox mode, one heap per VM, values that can't cross VMs. Four host rules: remove mlua's default `require`, turn on sandbox mode, copy only plain data (capabilities only through the host), give capabilities as arguments |
| Capabilities as objects | not tested | a userdata can't be forged, its metatable is locked, no table reaches it, and a narrowed one can't be widened. Between VMs that is a boundary. Inside one VM, any code given `getfenv` or `debug` climbs to its caller |
| Package panics the host | yes | none found |
| Compile-time code | `defmacro`: more authority than the package | none in Luau; Fennel's macros run in the package's own VM, with less than the package's authority |
| Unprotectable in-process | a VM bug (97k lines of Rust, 252 `unsafe` sites); one huge allocation aborts ae | a VM bug (63k lines of C++, plus mlua's `unsafe`); Luau is designed for, and run at scale on, untrusted code |
| **2. Runaways** | partly. Loops interrupted (about 27 µs). No recursion limit, no memory limit: the host counts with a global allocator. A huge allocation aborts | yes. Loops interrupted (about 30–40 µs), including code that catches the interrupt, once the host makes mlua's one-shot interrupt sticky. Stack limit built in. Memory limit per VM built in: a huge allocation is an error |
| One long builtin | not interruptible | not interruptible, but bounded by the memory limit |
| **3. Cost: one engine** | 1.4 ms, 3.1 MiB | 0.14–0.25 ms, 0.45 MiB |
| Ten packages | 12.7 ms, 30.7 MiB | 0.75–1.9 ms, 4.7 MiB |
| Call and return | 0.12–0.17 µs | 0.07–0.37 µs |
| Minimap of 10,000 lines (Rust: about 1.2 ms) | 161 ms (130×) | 21.6 ms (19×) |
| Build | 69 crates, pure Rust, 30 s clean release | 6 crates and a C++17 compiler, 57 s clean release |
| Language for package authors | a Scheme without Steel's standard library, which can't be offered safely | Luau as shipped (typed, gradual); a Lisp is still available through Fennel |
| Live programming | not tested | Fennel lines compiled in a VM with no capability, loaded as source: 0.1 ms a line, 16 ms to start |
| Tail calls | proper | none: about 20,000 frames, then "stack overflow". A compiler would need loops for self tail calls (cheaper than the call) and trampolines for mutual ones (1.4–3.3× a call) |

Fennel on Luau:

- **The compiler runs inside the sandboxed VM, and its macros are
  safe.**
- **What breaks is everything that reads files** (`import-macros`,
  `include`, `dofile`).
- **Loading the compiler into each package costs 14.5 ms and 1.6 MiB,
  and code it compiles in the VM runs at half speed:** its `setfenv`
  turns off Luau's fast paths.
- **Compiled once on the host, Fennel runs at Luau's speed.**
- **Tail recursion is the one thing a Lisp author would miss**, and
  Fennel has no pass for it today.

## Where this stands

- **Steel is rejected** for the light tier:
  - its isolation depends on five workarounds around its internals;
  - one allocation can abort ae;
  - it is 7 times slower than Luau on the same code;
  - it can't offer its own standard library.
- **Luau is the strongest candidate measured so far**, and the draft
  below says how it would be used.
- **Nothing is decided until the third spike reports**: a small Lisp
  VM of ae's own, in safe Rust, asked the same questions (see
  "Alternatives considered"). This ADR then chooses between it and
  Luau.

## Draft decision, if Luau is chosen

**Luau is the light tier's engine.** Fennel is supported as a source
language, compiled to Luau by the host.

1. **Each light package runs in its own Luau VM**, built as the spike
   builds it:
   - mlua's `luau` feature;
   - the safe standard library, without mlua's default `require`;
   - then sandbox mode, a memory limit, and a sticky interrupt.
2. **Capabilities are objects, given as arguments.** For each effect a
   package declares (ADR 0019 §2), the host makes a capability (a
   userdata) and passes it to the package's code; no global holds one.
   The host may narrow it (a directory, say) before granting it. A
   capability crosses to another package only through the host, only
   if the receiver declared the effect, and never wider than the
   sender held it.
3. **Every call into a package runs under a time budget.** A watchdog
   arms the VM's interrupt, which raises at every safepoint until the
   host disarms it. The memory limit is set per package, from its
   manifest within a ceiling ae sets.
4. **Only plain data crosses between packages**, copied by the host.
   No functions, no metatables, no cycles. The host never loads
   anything a package produced in binary mode: Luau doesn't verify
   bytecode.
5. **Third-party packages may run in-process.** Two things make that
   reasonable, where it wasn't with Steel:
   - every attack in the spike either failed by construction or was
     covered by a rule the host keeps in one place;
   - the engine is designed to run untrusted code.

   `ae install` (ADR 0019 §3) shows a package's effects before
   installing, as planned. The heavy tier stays for packages that
   need what a VM can't safely give: long computations, native code,
   processes, or a crash that must not take ae with it.
6. **Fennel is compiled by the host, not in the package.** `ae install`
   (or a build step for official packages) compiles `.fnl` to Luau in
   a throwaway sandboxed VM, and resolves `import-macros` and `include`
   from the package's own files. The package's VM never loads the
   compiler.
7. **The REPL follows the spike's path.** A line is compiled in a VM
   that holds no capability, under its own budget; only text leaves
   it; the package loads it as source, in text mode, under the
   package's budget and with exactly the package's authority.
8. **Hot work stays in Rust.** Packages decide and compose. Anything
   that walks a whole buffer is a host function the package calls,
   behind an effect like any other.
9. **ae builds with `panic = "unwind"`**, which CI checks, and catches
   unwinds where packages meet the host, since mlua panics when a value
   is passed to the wrong VM.
10. **The attack tests move into ae's own test suite** when the real
    integration lands, so an mlua or Luau upgrade that weakens a rule
    fails CI.

**What would reopen it:**

- a Luau or mlua release that breaks one of the spike's rules (sandbox
  mode, the memory limit, the interrupt, VM-bound values) without a
  replacement;
- a published sandbox escape in Luau that isn't fixed promptly.

## Alternatives considered

- **Steel.** Rejected, on the evidence of the Steel spike (PR #87,
  [`docs/spikes/steel.md`](../spikes/steel.md)) and the comparison
  above. The first draft of this ADR proposed it, with only official
  packages in-process; that draft is in this file's history.
- **A small Lisp VM of ae's own, in safe Rust, specialised for ae's
  extensions.** The next spike, and this ADR waits for it. It is worth
  measuring because it could remove what Luau costs:
  - no C++ toolchain and no `unsafe` at the boundary;
  - proper tail calls and a Lisp as the native language, not compiled
    to another one;
  - capabilities, budgets and memory accounting designed in from the
    start, not added by host rules.

  It has to answer the same questions, with the same attacks ported, the
  same interrupt and memory tests, the same minimap, the same
  capability tests and the same REPL path, and say what writing and
  maintaining a VM costs ae. Luau is 19 times slower than Rust on the
  minimap; a simple interpreter could easily be slower still, and the
  spike has to measure by how much.
- **WebAssembly.** Not measured here, and still an option for portable,
  isolated computation: a package's heavy work compiled to WASM and run
  with its own memory and fuel limits, in-process or in a helper. It
  isn't a scripting language for the light tier: no REPL, no Lisp, and
  every package would need a toolchain of its own.

## Consequences, if Luau is chosen

- ae's build needs a C++17 compiler on every platform, and clean
  release builds take longer (about 27 s more than with Steel on the
  test machine).
- Package authors write Luau, or Fennel compiled to Luau. The "Lisp
  embutido" of the original roadmap (ADR 0006, ADR 0007 §6) becomes
  Fennel, without proper tail calls unless ae adds a compiler pass
  for them.
- mlua panics when a value from one VM is passed to another. ae must
  catch unwinds at the boundary, or make that mistake impossible in its
  own API (only `transfer` and `delegate` ever touch two VMs).
- Long builtins, such as pattern matching with heavy backtracking, are
  only bounded by the memory limit and the builtins' own complexity.
  If one turns out to matter, its host wrapper limits the input size.
- `spikes/steel-spike` and `spikes/luau-spike` stay in the workspace
  until the real integration replaces them. After that, steel-spike
  can go.

## What other ADRs will need once this is accepted

Not changed yet. Once this ADR is decided, whichever engine it picks:

- **[0002](0002-licenca-mpl.md)** (MPL-2.0, superseded by 0012): it
  says ae would depend on Steel under MPL-2.0. Steel is MIT OR
  Apache-2.0, and wasn't adopted. As a superseded ADR it only needs a
  note pointing here.
- **[0007](0007-configuracao-em-camadas.md)**: the programmable layer
  is "Steel", with `init.scm` (§1, §5, §6, "Fora de escopo"). Name the
  chosen engine and its init file. §6's third condition (a command gets
  only the functions of its declared effects) becomes "only the
  capabilities of its declared effects, as arguments".
- **[0012](0012-licenca-gpl.md)**: §2's example of in-process code is
  "um script Steel". Make it the light tier's engine. For Luau, add
  that C++ linked into ae (Luau, MIT) counts as in-process like any
  crate. `deny.toml` needs no change.
- **[0013](0013-linha-de-comando.md)**: §6 reserves `(` for "Lisp/Steel"
  expressions and shows "avaliar expressões chega com o Steel". Point it
  at the REPL path above.
- **[0014](0014-linha-de-comando-direta.md)**: §3's table names the `(`
  submode `Steel`, and "Consequências" lists
  `CommandLineMode::Steel`. Rename both after the engine, or to
  something neutral like `Eval`. The code follows: `CommandLineMode::Steel`
  in `crates/ae/src/command_line.rs`, the catalog key
  `command-line-steel-not-implemented` in `en.ftl` and `pt-BR.ftl`,
  and a comment in `crates/ae-commands/src/commands.rs`.
- **[0019](0019-platform-of-pieces.md)**: the status, §1 ("light
  packages in Steel"), §3's heading and its last line ("arrives with
  Steel in phase 6") name Steel. Its "Related decisions" line about this
  ADR describes the Steel draft (third-party packages in the heavy
  tier) and links to this file by its current name. §2's "invisible by
  construction" can cite capabilities as objects. If this file is
  renamed once decided, that link changes with it.
