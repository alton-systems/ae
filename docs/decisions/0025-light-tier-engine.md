# 0025 — Steel for the light tier, with limits

- **Status:** Proposed
- **Date:** 2026-12-21

## Context

The platform of pieces ([ADR 0019](0019-platform-of-pieces.md)) has
two tiers of packages. Light packages are written in Steel and run
inside ae. Heavy packages run as separate processes. The provisional
direction for Steel (16/12/2026) set three conditions:

- capabilities are the only boundary, and the runtime enforces them;
  hiding functions doesn't count;
- nothing runs or gains authority without authorization;
- heavy things run as separate processes.

The fallback was **plan B**: if Steel can't isolate packages, third-party
packages go to the heavy tier, where the operating system isolates
them.

The spike in [`docs/spikes/steel.md`](../spikes/steel.md) tested this
against `steel-core` 0.8.3. Its tests run in CI (`spikes/steel-spike`).
The findings that decide this ADR:

1. **Steel doesn't isolate by itself.** Every engine Steel offers lets
   a package that declared no effects read any file or start a process:
   - `Engine::new_sandboxed()` still has `steel/process`;
   - `defmacro` runs at compile time in a kernel engine that has
     `Engine::new`, `eval` and `command`, even inside
     `Engine::new_raw()`;
   - `require` reads any file at compile time, and its errors leak the
     contents.
2. **We can build an engine that holds, but only with five rules in
   the host:**
   - build bottom-up from `new_raw_no_kernel` with an allowlist;
   - never register module objects, which are shared and writable
     across engines;
   - refuse `require` in source;
   - let only plain data cross between packages, because a closure that
     crosses runs with the authority of the engine that calls it;
   - catch panics.

   With those rules, the 22 attack tests pass. Each rule works around a
   Steel internal that could change in any release, and a test proves
   that every one of them is needed.
3. **Some things can't be stopped in-process.** A single huge
   allocation aborts ae. A memory-safety bug in about 97,000 lines of
   VM, with 252 `unsafe` sites, is an escape.
4. **Interrupting works for code in the VM** (about 30 µs to land, and
   the engine stays usable). Interrupting doesn't work for a single
   long primitive. Steel has no memory budget and no recursion limit:
   the host has to count allocations itself, as the spike does.
5. **Steel is cheap to start and call, and slow at computing.**
   - One light engine: 1.4 ms and 3.1 MiB. Ten: 13 ms and 31 MiB, next
     to ae's 6 ms and 10 MiB today.
   - A call to Steel and back: 0.12 to 0.17 µs.
   - The minimap of 10,000 lines: 161 ms in Steel, 1.3 ms in Rust.
6. **Steel's standard prelude can't be offered.** It needs
   `steel/meta`, which is an escape hatch, so light packages get a
   smaller language with a prelude of our own.

## Decision

**Adopt Steel for the light tier, with limits: only official packages
run in-process. Third-party packages go to the heavy tier (plan B)**
until the conditions below are met.

1. **In-process means official.** A package runs in ae's process only
   if it ships with ae, or comes from a source ae trusts the way it
   trusts its own code: reviewed, and pinned by hash. For these
   packages, capabilities are **least privilege**. They contain bugs
   and keep each package's effects visible and enforced. They are not
   a defence against a malicious author.
2. **Everything else is a heavy package.** A third-party package runs
   as a separate process and talks to ae over the protocol. It can
   still be written in Steel: the process embeds its own Steel, with
   its effects granted by the protocol. The OS boundary is what makes
   it safe to install. `ae install` (ADR 0019 §3) installs third-party
   packages into this tier.
3. **The light engine follows the spike's five host rules**
   (`docs/spikes/steel.md`, question 1), and ae's test suite keeps the
   attack tests, so a Steel upgrade that breaks a rule fails CI.
4. **Every call into a package runs under a budget:** a time watchdog
   on Steel's interrupt flag, and a memory watchdog over a counting
   global allocator. A package whose call panics is unloaded, and the
   user is told.
5. **Hot work stays in Rust.** Packages decide and compose. Anything
   that walks a whole buffer runs as a host primitive the package
   calls, behind an effect like any other.
6. **Packages load lazily**, on the first command or event that needs
   them, so their cost doesn't add up at startup.

**Conditions to revisit point 1** (letting third-party packages run
in-process). All of these would have to hold:

- Steel offers a capability-safe engine upstream: no compile-time
  kernel with authority, no file reads by `require` unless the host
  provides them, and modules that belong to one engine.
- Steel has a heap limit per engine, and its primitives check sizes
  before allocating.
- An independent review of the VM's `unsafe` code finds nothing
  exploitable.

## Consequences

- Third-party packages pay for a process: startup, a protocol, and no
  direct access to the buffer. That's the price of not trusting their
  authors, and it's the same price heavy packages already pay.
- The protocol for heavy packages becomes the main extension surface,
  not a niche. It needs its own ADR before `ae install` exists.
- Official packages get a small Scheme without Steel's standard
  library. If that turns out to be too little, the fix is to grow our
  prelude from pure parts, never to load `steel/meta`.
- ADR 0002 and ADR 0012 said Steel is MPL-2.0. `steel-core` 0.8.3 is MIT
  OR Apache-2.0, which is compatible with ae's licence. Nothing
  changes.
- `spikes/steel-spike` stays in the workspace until the real
  integration replaces it, so its tests keep checking each Steel
  upgrade.
