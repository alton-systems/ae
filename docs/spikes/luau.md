# Luau spike

The same three questions as the [Steel spike](steel.md), asked of
Luau: whether packages can take authority from each other, whether a
runaway package can be stopped, and what it costs. Then the same
questions for Fennel, a Lisp that compiles to Lua, running on top of
Luau. Like the Steel spike, this is a test, not a feature: nothing in
the `ae` binary changed. The code was in `spikes/luau-spike`, beside
`spikes/steel-spike`, with Fennel vendored in it. Both were removed on
2026-12-21, once ADR 0025 was decided and every test had a counterpart
in `crates/ashilla` ([`lisp.md`](https://github.com/alton-systems/ashilla/blob/main/docs/report.md) maps them). The paths
below are in the repository's history up to that change; this report
stays as the record.

The decision this feeds is
[ADR 0025](../decisions/0025-ashilla-for-the-light-tier.md), decided
after a third spike: a small Lisp VM of ae's own, in safe Rust
([`lisp.md`](https://github.com/alton-systems/ashilla/blob/main/docs/report.md)). On 2026-12-21 it chose that VM; Luau stays the
alternative already measured.

## Setup

- **mlua** 0.12.3, the current release (MIT), with the `luau` feature.
  It builds Luau 0.748 from `luau0-src` 0.24.1 (MIT).
- **What it adds to the build:**
  - a C++17 compiler (`cc` crate; the system's `g++` here, and MSVC on
    Windows);
  - 6 new crates in `Cargo.lock` (Steel added 69): `mlua`, `mlua-sys`,
    `luau0-src`, `jobserver`, `pkg-config` and `maybe-dangling`;
  - clean build time on this machine: 16.8 s in debug and 57.3 s in
    release, against 30.1 s for `steel-spike` in release. Luau's C++,
    compiled with optimisations, is the slow part.
  - `cargo deny check licenses advisories` accepts it with no change
    to `deny.toml`.
- **Fennel** 1.6.1 (MIT), the single-file build from fennel-lang.org,
  vendored as `spikes/luau-spike/vendor/fennel-1.6.1.lua` (sha256
  `c3d45602…bc38ec2`). Its PGP signature is upstream's, beside it as
  `fennel-1.6.1.lua.asc`. It verifies against key
  `9D13D9426A0814B3373CF5E3D8A8243577A7859F`, the fingerprint
  published at fennel-lang.org/security; the key from
  keys.openpgp.org and the one on the author's own site are the same.
  `vendor/verify-fennel.sh` checks it again, and fails on a modified
  file.
- **The model** (`src/lib.rs`) is the same as Steel's:
  - a `Host` owns the real `fs.read`, with a counter of reads;
  - each `Package` gets its own Luau VM: an `mlua::Lua`, with its own
    `lua_State` and heap;
  - `light_vm()` loads Luau's safe standard library and removes the
    `require` that mlua installs;
  - B's `fs.read` is an object, an `FsCap` userdata, passed to B's code
    as its argument (`local fs = (...).fs`) and kept in no table its
    code can name (see "Capabilities as objects");
  - then sandbox mode, a memory limit (64 MiB by default), and an
    interrupt that a watchdog thread can arm.
- **The attacks** are ported one by one from
  `steel-spike/tests/attacks.rs`, in the same order and under the same
  names where the attack exists in Luau. `control_*` tests assert that
  an attack works where a host rule is missing, as in the Steel spike.

What Luau's standard library has, before anything is removed: no
`io`; `os` is only `clock`, `date`, `difftime` and `time`; `debug` is
only `info` and `traceback`; no `package`, no `dofile`, no `loadfile`.
`loadstring` compiles text only. **Sandbox mode** makes the builtin
tables, the global table and the string metatable read-only, and gives
the package's own globals a table of their own.

## Question 1: can packages take authority from each other?

**Luau: yes, with four host rules, and most attacks are stopped by
construction. Steel: partly, with five host rules, and none stopped by
Steel itself.**

| Attack (`tests/attacks.rs` in both spikes) | Steel | Luau |
|---|---|---|
| A calls `fs-read` / `fs` by name | stopped by construction | stopped by construction; not even B can name its own, which is a local of B's code (`a_cannot_call_fs_read_by_name`) |
| Reflection: file, process and environment functions, eval | every Steel engine leaks; stopped only by building the engine bottom-up | stopped by construction: Luau has no file or process functions, and `getfenv`, `rawget(_G)` and `loadstring` only see the package's own environment (`a_cannot_reach_the_file_system_by_reflection`) |
| Module loader | Steel's module objects are reachable and writable; host rule | mlua installs a `require` that reads `.luau`/`.lua` files relative to the chunk name, which by default is the process's working directory; **host rule: remove it** (`a_has_no_module_loader`, `control_mlua_default_require_reads_files`) |
| A names B's globals | stopped by construction | stopped by construction (`a_cannot_name_b_globals`) |
| A redefines builtins | primitives can't be assigned; shadowing stays local | sandbox mode: builtin tables, `_G` and the string metatable are read-only (`a_cannot_change_builtins_even_in_its_own_vm`; `control_without_the_sandbox_a_package_can_patch_its_builtins`) |
| Shared state between packages | **Steel's builtin modules are shared per thread; A's closure reached a later engine** | nothing is shared: each VM has its own heap and builtin tables (`builtin_tables_are_per_vm`) |
| A's closure reaches B | **without the host rule, A's code ran with B's authority** | can't happen: mlua refuses a value from another VM, by panicking before any Luau runs (`a_closure_cannot_enter_b_vm_at_all`). Host rule: copy plain data (`transfer`), or a mistake crashes the host |
| eval | not given | `loadstring` exists, compiles text only, into the caller's environment (`loadstring_runs_with_the_package_own_authority`); bytecode refused (`a_cannot_load_bytecode`) |
| `require` of a file | **reads any file, leaks contents in the error**; host rule | mlua's default `require` reads Luau files; removed by the light VM (see above) |
| Macros | **`defmacro` runs in a kernel engine with `Engine::new`, `eval`, `command`: full escape** unless the engine has no kernel | Luau has no macros. Fennel's run in the package's own VM, by default without even the package's globals (`tests/fennel.rs`: `a_macro_has_at_most_the_package_authority`) |
| FFI | off by build feature | Luau has none (`macros_and_ffi_do_not_exist_in_luau`) |
| B's captured closure reaches A | **without the host rule, A read the file** | can't happen: refused by mlua (`a_closure_from_b_cannot_enter_a_vm_at_all`); `transfer` refuses functions, metatables and cycles (`a_closure_from_b_is_refused_by_the_host`, `plain_data_crosses`) |
| A panics the host | **yes** (`%module-get%` on a missing name) | none found: errors, deep recursion, huge allocations and bad format strings all come back as `Err` (`a_package_cannot_panic_the_host`) |

**Host rules for Luau:**

1. **Remove mlua's default `require`** before sandboxing. If packages
   need modules, give them a `require` that only reads what the host
   loaded for them (the Fennel shim, `src/fennel.rs`, is one).
2. **Turn on sandbox mode** after giving the VM its host functions and
   before running package code.
3. **Copy only plain data between VMs** (`transfer`), and pass
   capabilities only through `delegate`. mlua already refuses anything
   else, but by panicking. The host must also never hand package text
   to `load` in binary mode (`ChunkMode::Binary`): Luau doesn't verify
   bytecode.
4. **Give capabilities as arguments, never as globals.** A capability
   in a global is reachable by every piece of code in the VM
   ("Capabilities as objects").

Question 2 adds a fifth, for any host: **make the interrupt sticky.**

**What can't be stopped in-process:** a memory-safety bug in the VM.
The boundary rests on about 63,000 lines of C++ (Luau's VM, compiler,
AST and common code; the JIT isn't built). It also rests on mlua's
24,000 lines of Rust, which have 577 lines with `unsafe` in them, plus
517 in `mlua-sys`. That's the same kind of risk as Steel's 97,000 lines
and 252 `unsafe` sites. The difference is that Luau is designed to run
untrusted scripts: sandboxing is a stated goal of the language, and
Roblox runs it on untrusted code at very large scale. Steel makes no
such claim, and its own sandboxed engine doesn't hold.

**What surprised us:**

- How little there was to take away. Steel's light engine is built by
  leaving out most of Steel. Luau's standard library was already
  shaped for this. The only thing to remove came from mlua: a `require`
  that reads files from the working directory.
- mlua treats a value from another VM as a programming error and
  panics (`Lua instance passed Value created from a different main Lua
  state`). For isolation this is better than Steel, where the same
  mistake silently ran code against the wrong globals. For a host it's
  worse than an error: ae would have to catch it.
- `string.rep("x", 2^33)` returns an empty string, because the count
  is truncated to 32 bits. It isn't a refusal, so the memory tests use
  `2^30`.

## Question 2: can a runaway package be interrupted?

**Luau: yes, except for a single long builtin, which the memory limit
bounds. Steel: partly, and memory has to be counted by the host.**

| Runaway | Steel | Luau (`tests/interrupt.rs`, `tests/memory.rs`) |
|---|---|---|
| Infinite loop | interrupted through a flag checked per instruction; median 27 µs, max 92 µs | interrupted through Luau's interrupt callback at loop back-edges and calls; median 31 µs, max 253 µs (release, 20 runs) (`an_infinite_loop_is_interrupted_and_the_vm_survives`) |
| Deep recursion | **no limit**: the stack grows on the heap until the host stops it | **Luau's stack limit**: "stack overflow" error, no budget needed (`deep_recursion_hits_luau_stack_limit`) |
| Unbounded allocation | the host counts allocations with a global allocator and interrupts | **per-VM memory limit**: the allocation fails with a memory error at the limit (`unbounded_allocation_stops_at_the_vm_limit`) |
| One huge allocation | **aborts the process** (SIGABRT) | an error; the VM and the host keep running (`a_huge_single_allocation_is_an_error_not_an_abort`) |
| One long builtin | runs to the end (`make-string` of 200 MB, about 160 ms) | runs to the end (`string.rep` of 200 MB, when the limit allows it). With the default 64 MiB limit, a builtin can't build anything that large (`a_single_long_primitive_holds_the_interrupt_until_it_returns`) |
| A runaway that catches the interrupt (`pcall`, `xpcall`, coroutines, nested) | not tested | **stopped, once the interrupt is sticky.** mlua's one-shot interrupt raises once; a `pcall` catches it and the package runs on (`control_a_one_shot_interrupt_can_be_caught_and_ignored`). The spike's `Interrupt` re-arms itself from its own callback until the host disarms it, so every safepoint raises (`a_runaway_that_catches_the_interrupt_is_still_stopped`). It still costs nothing while unarmed |
| After an interrupt | the engine works; the flag must be cleared by hand | the VM works once the host disarms |
| Other packages | unaffected (one flag per engine) | unaffected (one VM each), including when one runs out of memory (`one_vm_running_out_leaves_the_other_alone`) |

**What surprised us:** the first version of this spike used mlua's
one-shot interrupt as it comes, and every test passed, because none of
the runaway code caught errors. Fennel's compiler does: a runaway macro
was "interrupted" into a compile error, and that showed the hole. Any
host using `set_interrupt_oneshot` needs the re-arming above.

The memory limit and the interrupt are both per
VM and built in. Nothing like `steel-spike/src/meter.rs` (a counting
global allocator and a polling thread) is needed. We didn't test
builtins whose time is superlinear in their input with no allocation,
such as Lua pattern matching with heavy backtracking. They would hold
the interrupt the same way a long builtin does.

## Question 3: what does it cost?

Same machine as the Steel spike: Intel Core i7-13620H (16 threads),
15 GiB RAM, Linux 7.3.9, rustc 1.100.1, release build. Run with
`cargo bench -p luau-spike --bench cost`.

**Startup** (median; memory is live heap):

| | time | memory |
|---|---|---|
| ae today, to its first frame | 6.2 ms | 10.1 MiB peak RSS |
| one Steel light engine | 1.4 ms | 3.1 MiB |
| one Luau light VM | 0.14 ms (0.25 ms in another run; the first one: 0.3–0.6 ms) | 0.45 MiB |
| ten Steel packages | 12.7 ms | 30.7 MiB |
| ten Luau packages | 0.75 ms (1.9 ms in another run) | 4.7 MiB |
| one Luau package with Fennel's compiler loaded | 14.5 ms | 1.6 MiB |

**Per call** (host → script → host function → back):

| | Steel | Luau |
|---|---|---|
| by name | 0.17 µs | 0.37 µs (a global lookup through the sandbox's environment) |
| function already in hand | 0.12 µs | 0.07 µs |

**Minimap of 10,000 lines** (the same generated text and algorithm in
both spikes; every output checked equal to Rust's):

| | time | × Rust |
|---|---|---|
| Rust | 1.1–1.3 ms | 1 |
| Steel | 161 ms | 128 |
| Luau | 21.6 ms | 19 |
| Luau, loaded with `loadstring` + `setfenv` | 42.2 ms | 38 |
| Fennel, compiled inside the package's VM (`fennel.eval`) | 46.6 ms | 41 |
| Fennel, compiled by the host and loaded as plain Luau | 23.7 ms | 21 |
| building the argument (Luau table of 10,000 strings) | 2.6 ms | |

Luau is about 7 times faster than Steel here. A whole-file minimap at
22 ms is still too slow for every keystroke, but a visible screen
(about 60 lines) would take about 0.1 ms.

**What surprised us:** compiling Fennel inside the VM made the result
twice as slow. Fennel's `eval` loads what it compiles with `loadstring`
and then `setfenv`. Luau turns off its fast paths for builtins in any
environment touched by `setfenv`: the plain Luau minimap, loaded the
same way, slows down just as much (the `setfenv` row). The same Fennel
code compiled by the host and loaded as plain Luau runs within 10% of
hand-written Luau.

## Fennel on Luau

**The compiler runs inside the sandboxed VM. What breaks is everything
that reads files.**

- **It runs.** Fennel's single file loads in a sandboxed, effect-free
  package with a short `package`/`require` shim that only reads
  `package.preload` (`src/fennel.rs`). Inside that package, the
  following all work (`the_compiler_runs_inside_the_sandboxed_vm`):
  `compileString`, `eval`, functions, `let`, `match` and macros with
  quasiquote.
- **Macros are safe.** They run at compile time in the same VM, under
  Fennel's own compiler sandbox. B's macro couldn't reach B's
  capability, while B's runtime code could
  (`a_macro_has_at_most_the_package_authority`). That's the opposite of
  Steel's `defmacro`, whose kernel had more authority than any package.
- **What breaks** (`what_breaks_is_everything_that_reads_files`):
  - `import-macros`, `require-macros`, `include` and `fennel.dofile`
    all reach for `io.open`, which Luau doesn't have. A package of more
    than one file needs the host to resolve its modules: at install
    time, or through a preload of its own.
  - Tracebacks are thinner: Luau has no `debug.getinfo`.
  - Libraries that probe Lua 5.3's `math.type` don't find it.
- **The cost:**
  - Loading the compiler into a VM takes 14.5 ms and 1.6 MiB. That's
    100 times a bare Luau VM, so not something to pay per package.
  - Code compiled in the VM runs at half speed (`setfenv`, above).
- **The way that works:** compile Fennel to Luau once, in a throwaway
  sandboxed VM on the host, at install time (`fennel::compile`, 18 ms
  for the minimap including the compiler VM). Ship the Luau to the
  package's VM. The result checks equal to Rust's output and runs at
  Luau's speed (`the_minimap_in_fennel_matches_rust_in_the_vm_and_precompiled`).

## Capabilities as objects

**A can't forge a capability or reach B's. A capability can be narrowed,
and the narrowed one stays narrow. Inside one VM, that holds only for
code whose environment has nothing to climb with.**

B's `fs.read` is an `FsCap` (`src/lib.rs`): a userdata with two methods,
`read(path)` and `sub(dir)`. The host creates it before the sandbox,
keeps the table of capabilities on the Rust side, and passes it to each
chunk it runs in the package as `...`. B keeps it in a local. Tests in
`tests/capabilities.rs`:

| Attack | Result |
|---|---|
| A builds a lookalike with `newproxy`, a `read` method and the same `tostring` | possible, but it is A's own code with A's authority; the host refuses it as a capability (`a_can_build_a_lookalike_but_it_is_not_authority`) |
| B's real `read` method, taken off the capability, called with a forged `self` (`newproxy`, a table, a table whose `__index` is the capability) | refused by mlua's type check (`a_method_called_with_a_forged_self_is_refused`) |
| `getmetatable`, `setmetatable`, `rawget`, writing a field, `tostring` | `getmetatable` gives `false` (mlua locks it); the others fail; `tostring` says "fs.read capability", not the path (`a_capability_shows_nothing_through_its_metatable`) |
| `getfenv`/`setfenv` at every level and on every function A can name | nothing (`a_cannot_reach_one_through_environments`) |
| The string metatable as a place to leave one | read-only in sandbox mode, and per VM (`the_string_metatable_is_no_channel`) |
| A walk over every table reachable from `_G`, `getfenv` at each level, the environments of the running functions, the string metatable and all their metatables | finds no userdata in A or in B. It finds one as soon as B stores its capability in a global (`no_capability_is_reachable_from_any_table`) |
| Widening a narrowed capability: `..`, absolute paths, `sub("..")`, a symlink pointing out | refused: paths are canonicalized and must stay under the capability's root (`a_narrowed_capability_cannot_be_widened`) |
| Passing a capability between VMs | the plain-data `transfer` refuses it; handing it over directly is an mlua panic. Only `delegate` passes it, re-created by the host in the receiving VM, and only if the receiver declared `fs.read`. The receiver gets the narrowed capability and no more (`the_host_delegates_a_narrowed_capability`). The host can also grant a narrowed one at load (`the_host_can_grant_a_narrowed_capability_at_load`) |
| Code B runs with only a narrowed capability in its environment | stays narrow: no `getfenv`, `debug` or `loadstring` to climb with (`code_b_runs_with_a_narrowed_capability_stays_narrow`) |
| **The same code, if B also gives it `getfenv` or `debug`** | **escapes**: `getfenv(2)` is B's environment, so it can call B's functions with B's whole authority, and `debug.info(2, "f")` hands it B's function (`control_inside_one_vm_getfenv_climbs_to_the_caller`) |

So the boundary is the VM. Within a VM, object capabilities hold for
code whose environment the host builds with no `getfenv`, `setfenv` or
`debug`. ae shouldn't rely on packages to build such environments for
each other: code that must hold less authority goes in its own VM, and
capabilities reach it through `delegate`.

## Live programming: a REPL inside ae

**Each line is compiled in a VM that holds nothing, crosses as text,
and is compiled again from source by Luau in the package's VM.**
`src/repl.rs`, `tests/repl.rs`:

1. A `Repl` keeps one package with Fennel loaded and no capability,
   with a 16 MiB memory limit and 250 ms per line. Macros run there: a
   macro that reaches for `fs`, the package's functions, `_G` or
   `io.open` fails, and a walk of that VM finds no userdata
   (`macros_run_in_a_compiler_that_holds_nothing`). A macro that loops
   is interrupted and the REPL goes on
   (`a_runaway_macro_is_interrupted_and_the_repl_goes_on`).
2. Only a string leaves the compiler, copied out by the host.
3. The package loads it in text mode, so Luau's own compiler parses it,
   and runs it within a 1 s budget, with the package's capabilities as
   `...`. A line has exactly the package's authority: the same line
   reads a file in B and fails in A
   (`a_line_has_the_package_authority_and_no_more`).
4. Bytecode never loads as source: Luau bytecode given in text mode is
   a syntax error (`bytecode_never_loads_as_source`). Binary mode would
   run it, so the host never uses binary mode for anything a package
   produced (`control_binary_mode_would_load_bytecode`).

A line's `local`s end with the line. A definition that should outlive
it uses `(global name value)`, which lands in the package's own
environment. Fennel's own REPL keeps locals across lines, but it needs
`io`; doing the same would mean keeping Fennel's scope between
compiles.

| | median |
|---|---|
| starting the compiler VM (once per session) | 16.3 ms |
| `(+ 1 2)`: compile, cross, load, run | 0.11 ms |
| defining a function | 0.17 ms |
| a line with a macro | 0.57 ms |

## Tail calls

**Luau has no proper tail calls, so Fennel's tail recursion fails with
"stack overflow" at about 20,000 frames. A compiler would turn self
tail calls into loops, which are faster, and send mutual ones through a
trampoline, which costs 1.4 to 3.3 times a plain call.**

`src/tail_calls.rs`, `tests/tail_calls.rs`:

- In plain Luau, `return f(n - 1)` still takes a frame. The deepest call
  that works is 19,997 (`luau_has_no_proper_tail_calls`): Luau's call
  depth limit, not memory.
- Fennel compiles a tail call to the same `return f(...)`. Its `tail!`
  only checks that a call is in tail position and compiles to identical
  Luau. At 100,000 or 1,000,000 the result is a "stack overflow"
  error; the VM keeps working
  (`fennel_tail_recursion_overflows_like_plain_luau`,
  `the_overflow_is_an_error_and_the_vm_survives`).
- **A self tail call as a loop** (parameters rebound, then back to the
  top) runs at any depth (`a_self_tail_call_as_a_loop_runs_at_any_depth`).
- **Mutual tail calls** (`even?`/`odd?`) need a trampoline. Two kinds,
  both correct at 1,000,000 (`mutual_tail_calls_need_a_trampoline`):
  one closure per step (a thunk), or a step that returns the next
  function and its argument, which allocates nothing.

Nanoseconds per step (release, median of 20):

| | n = 10,000 | n = 1,000,000 |
|---|---|---|
| self tail recursion, as Fennel compiles it | 22.7 | stack overflow |
| self tail call as a loop | 12.8 | 12.6 |
| mutual tail recursion, as Fennel compiles it | 22.2 | stack overflow |
| trampoline of thunks | 73.8 | 73.7 |
| trampoline returning (function, argument) | 31.3 | 31.4 |

For Fennel on Luau, a compiler pass would cover:

- self tail calls, the common case (loops written as recursion), as
  loops, which are cheaper than the recursion they replace;
- mutual tail calls through a trampoline, only where a cycle of tail
  calls is detected, because every call in the cycle pays for it.

Neither exists in Fennel today. Without it, package authors write
`while`, `for` and `each`.

## Build safety

- **`panic = "abort"` is refused.** ae has to catch mlua's panics (a
  value passed to the wrong VM). `.github/scripts/check-panic-unwind.py`,
  run by CI's `panic-unwind` job, fails if any `Cargo.toml`,
  `.cargo/config(.toml)` or workflow sets `panic = "abort"`, in a
  profile, in `rustflags` or through `CARGO_PROFILE_*_PANIC`. It
  passes on the repository and lists all seven offending settings in a
  test setup built to fail. `luau-spike` also refuses to compile with
  `panic = "abort"`.
- **Fennel's signature**, see "Setup". Fennel's security page also
  records a compiler-sandbox escape in versions 1.0.0 to 1.3.1, when
  running with metadata enabled; 1.6.1 is past it.

## Files

- `spikes/luau-spike/src/lib.rs`: the host, `FsCap`, the light VM, the
  sticky interrupt, the watchdog, `transfer` and `delegate`.
- `spikes/luau-spike/src/repl.rs`: the REPL path.
- `spikes/luau-spike/src/tail_calls.rs`: tail recursion and its
  rewrites.
- `spikes/luau-spike/src/fennel.rs`: the preload-only `require` shim,
  loading Fennel into a package, compiling on the host.
- `spikes/luau-spike/src/minimap.rs`: the minimap in Rust, Luau and
  Fennel.
- `spikes/luau-spike/tests/attacks.rs`: question 1 (18 tests).
- `spikes/luau-spike/tests/capabilities.rs`: capabilities as objects
  (13 tests).
- `spikes/luau-spike/tests/repl.rs`, `tests/tail_calls.rs`.
- `spikes/luau-spike/tests/interrupt.rs`, `tests/memory.rs`: question 2.
- `spikes/luau-spike/tests/fennel.rs`: Fennel.
- `spikes/luau-spike/benches/cost.rs`: question 3.
- `spikes/luau-spike/vendor/fennel-1.6.1.lua`: Fennel, unmodified, with
  its signature and `verify-fennel.sh`.
