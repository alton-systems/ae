# 0025 — The light tier's engine: Luau, not Steel

- **Status:** Proposed
- **Date:** 2026-12-21. Revised 2026-12-21 with the Luau spike. The
  first draft proposed Steel with limits, and was called "Steel for
  the light tier, with limits".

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

ADR 0019 assumed the light tier would be Steel. Two spikes asked the
same three questions of two engines, with the same model (a host, one
engine per package, A with no effects, B with `fs.read`), the same
attacks, the same runaway code and the same 10,000-line minimap:

- [`docs/spikes/steel.md`](../spikes/steel.md): `steel-core` 0.8.3;
- [`docs/spikes/luau.md`](../spikes/luau.md): Luau 0.748 through mlua
  0.12.3, with Fennel 1.6.1 on top.

Both spikes' tests run in CI (`spikes/steel-spike`,
`spikes/luau-spike`).

| | Steel | Luau |
|---|---|---|
| **1. Isolation** | partly. Every engine Steel offers leaks: `new_sandboxed` can start processes, `defmacro` runs in a kernel with full authority, `require` reads and leaks files, builtin modules are shared and writable across engines. Holds only with five host rules, each working around a Steel internal | yes. Most attacks are stopped by construction: no file or process functions, read-only builtins in sandbox mode, one heap per VM, values that can't cross VMs. Three host rules: remove mlua's default `require`, turn on sandbox mode, copy only plain data |
| Package panics the host | yes | none found |
| Compile-time code | `defmacro`: more authority than the package | none in Luau; Fennel's macros run in the package's own VM, with less than the package's authority |
| Unprotectable in-process | a VM bug (97k lines of Rust, 252 `unsafe` sites); one huge allocation aborts ae | a VM bug (63k lines of C++, plus mlua's `unsafe`); Luau is designed for, and run at scale on, untrusted code |
| **2. Runaways** | partly. Loops interrupted (about 27 µs). No recursion limit, no memory limit: the host counts with a global allocator. A huge allocation aborts | yes. Loops interrupted (about 30 µs). Stack limit built in. Memory limit per VM built in: a huge allocation is an error |
| One long builtin | not interruptible | not interruptible, but bounded by the memory limit |
| **3. Cost: one engine** | 1.4 ms, 3.1 MiB | 0.14–0.25 ms, 0.45 MiB |
| Ten packages | 12.7 ms, 30.7 MiB | 0.75–1.9 ms, 4.7 MiB |
| Call and return | 0.12–0.17 µs | 0.07–0.37 µs |
| Minimap of 10,000 lines (Rust: about 1.2 ms) | 161 ms (130×) | 21.6 ms (19×) |
| Build | 69 crates, pure Rust, 30 s clean release | 6 crates and a C++17 compiler, 57 s clean release |
| Language for package authors | a Scheme without Steel's standard library, which can't be offered safely | Luau as shipped (typed, gradual); a Lisp is still available through Fennel |

Fennel on Luau:

- **The compiler runs inside the sandboxed VM, and its macros are
  safe.**
- **What breaks is everything that reads files** (`import-macros`,
  `include`, `dofile`).
- **Loading the compiler into each package costs 14.5 ms and 1.6 MiB,
  and code it compiles in the VM runs at half speed:** its `setfenv`
  turns off Luau's fast paths.
- **Compiled once on the host, Fennel runs at Luau's speed.**

## Decision

**Luau is the light tier's engine. Steel is not adopted.** Fennel is
supported as a source language, compiled to Luau at install time.

1. **Each light package runs in its own Luau VM**, built as the spike
   builds it:
   - mlua's `luau` feature;
   - the safe standard library, without mlua's default `require`;
   - the host functions for the package's declared effects (ADR 0019
     §2), and nothing else;
   - then sandbox mode, a memory limit, and an interrupt handle.
2. **Every call into a package runs under a time budget.** A watchdog
   arms the VM's interrupt. The memory limit is set per package, from
   its manifest within a ceiling ae sets.
3. **Only plain data crosses between packages**, copied by the host.
   No functions, no metatables, no cycles. The host never loads
   bytecode it didn't produce itself.
4. **Third-party packages may run in-process.** Two things make that
   reasonable now, where it wasn't with Steel:
   - every attack in the spike either failed by construction or was
     covered by a rule the host keeps in one place;
   - the engine is designed to run untrusted code.

   `ae install` (ADR 0019 §3) shows a package's effects before
   installing, as planned. The heavy tier stays for packages that
   need what a VM can't safely give: long computations, native code,
   processes, or a crash that must not take ae with it.
5. **Fennel is compiled on the host, not in the package.** `ae install`
   (or a build step for official packages) compiles `.fnl` to Luau in
   a throwaway sandboxed VM, and resolves `import-macros` and `include`
   from the package's own files. The package's VM never loads the
   compiler.
6. **Hot work stays in Rust.** Packages decide and compose. Anything
   that walks a whole buffer is a host function the package calls,
   behind an effect like any other.
7. **The attack tests move into ae's own test suite** when the real
   integration lands, so an mlua or Luau upgrade that weakens a rule
   fails CI.

**Steel is rejected** for the light tier:

- its isolation depends on five workarounds around its internals;
- one allocation can abort ae;
- it is 7 times slower than Luau on the same code;
- it can't offer its own standard library.

The first draft's fallback ("only official packages in-process") is
no longer needed with Luau.

**Conditions that would reopen this:**

- a Luau or mlua release that breaks one of the spike's rules (sandbox
  mode, the memory limit, the interrupt, VM-bound values) without a
  replacement;
- a published sandbox escape in Luau that isn't fixed promptly.

## Consequences

- ae's build needs a C++17 compiler on every platform, and clean
  release builds take longer (about 27 s more than with Steel on the
  test machine).
- Package authors write Luau, or Fennel compiled to Luau. The "Lisp
  embutido" of the original roadmap (ADR 0006, ADR 0007 §6) becomes
  Fennel. Where ADR 0007, ADR 0013 and ADR 0014 say Steel, they mean
  the light tier's engine. For example, `(` on the command line
  evaluates a Fennel expression, compiled by the host.
- mlua panics when a value from one VM is passed to another. ae must
  catch unwinds at the boundary, or make that mistake impossible in its
  own API (only `transfer` ever touches two VMs).
- Long builtins, such as pattern matching with heavy backtracking, are
  only bounded by the memory limit and the builtins' own complexity.
  If one turns out to matter, its host wrapper limits the input size.
- `spikes/steel-spike` and `spikes/luau-spike` stay in the workspace
  until the real integration replaces them. After that, steel-spike
  can go.
- ADR 0002 and ADR 0012 assumed Steel was MPL-2.0. In fact both
  candidates are permissive: Steel is MIT OR Apache-2.0, and Luau, mlua
  and Fennel are MIT. Nothing changes for ae's licence.
