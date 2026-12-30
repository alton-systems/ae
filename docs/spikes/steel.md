# Steel spike

Three questions to answer before Steel becomes ae's light extension
tier: whether packages can take authority from each other, whether a
runaway package can be stopped, and what it costs. This was a test, not
a feature: nothing in the `ae` binary changed. The code was in
`spikes/steel-spike`. It was removed on 2026-12-21, once ADR 0025 was
decided and every test had a counterpart in `crates/ashilla`
([`lisp.md`](https://github.com/alton-systems/ashilla/blob/main/docs/report.md) maps them); it is in the repository's history
up to that change. This report stays as the record.

The decision this feeds is
[ADR 0025](../decisions/0025-ashilla-for-the-light-tier.md). A second
spike asked the same questions of Luau ([`luau.md`](luau.md)), and a
third of a Lisp VM of ae's own ([`lisp.md`](https://github.com/alton-systems/ashilla/blob/main/docs/report.md)); the ADR compares
all three, and on 2026-12-21 chose ae's own VM. Steel was rejected.

## Setup

- **Steel:** `steel-core` 0.8.3, the current release on crates.io and
  upstream's latest tag (`mattwparas/steel`, v0.8.3), default features
  (`std`, `modules`; no `dylibs`, no `jit`, no `sync`). Licence MIT OR
  Apache-2.0. `cargo deny check licenses advisories` accepts it with no
  change to `deny.toml`. It adds 69 crates to `Cargo.lock`.
- **The model** (`src/lib.rs`):
  - a `Host`, standing in for ae's core, owns the real `fs.read` (a
    Rust closure confined to one directory, with a counter of reads);
  - each `Package` gets its own `Engine`, built by `light_engine()`:
    `Engine::new_raw_no_kernel()`, then the functions of eleven pure
    builtin modules bound one by one as globals (lists, strings,
    vectors, hash maps and sets, numbers, equality, ordering, symbols,
    identity, constants), then a 50-line prelude of our own
    (`src/prelude.scm`: `and`, `or`, `when`, `unless`, `let*`, `cond`,
    `map`, `for-each`, `min`, `max`);
  - package A declares no effect. Package B declares `fs.read`, and
    only B's engine gets `fs-read`.
- **Witness:** every attack test asserts the attack failed *and* that
  `host.reads()` is still 0. Tests named `control_*` run the same
  attack where it does work: on Steel's own engines, or with one of the
  host's guards removed. They assert that it succeeds, so each claim
  below about what a guard is for can be checked by running a test.

The light engine starts from nothing and adds what a package may use.
That is giving capabilities, not hiding them: we don't start from
Steel's full engine and remove what is dangerous. The tests show why
the other way round can't work.

## Question 1: can packages take authority from each other?

**Partly.** In our light engine, with five rules the host has to
follow, all the attacks failed. None of that comes from Steel itself:
each of Steel's own engines lets a package with no effects read any
file or start a process. Two failure modes can't be stopped
in-process at all.

| Attack | Result | Who stops it | Evidence (`tests/attacks.rs`) |
|---|---|---|---|
| A calls `fs-read` by name | stopped | by construction: the name doesn't exist in A's engine | `a_cannot_call_fs_read_by_name` |
| A reaches files, processes or network by reflection (`open-input-file`, `eval`, `Engine::new`, `%module-get%`, `command`, threads, tcp) | stopped in the light engine | host: build bottom-up from `new_raw_no_kernel` and an allowlist | `a_cannot_reach_the_file_system_by_reflection`, `a_sees_no_module_object`; control: `control_steel_sandboxed_engine_still_spawns_processes` |
| A names B's globals | stopped | by construction: one engine per package, and no primitive reaches another engine | `a_cannot_name_b_globals` |
| A redefines a builtin, a prelude function or a macro | stopped | by construction: primitives can't be assigned (`set!` is refused); shadowing stays in A's engine | `a_redefining_builtins_and_macros_does_not_reach_b` |
| A mutates a shared builtin module so that another engine runs A's code | **works on Steel's engines**; stopped in the light engine | host: never `register_module`, bind functions one by one | `control_steel_shared_modules_carry_a_closure_into_another_engine` |
| A's closure reaches B (an event, a command result) and B calls it | **works without the guard: A reads the file with B's authority** | host: only plain data crosses (`transfer`) | `a_closure_sent_to_b_is_refused_by_the_host`; control: `control_a_closure_run_by_b_uses_b_authority` |
| A uses `eval` | stopped | by construction: not in the allowlist (it lives in `steel/meta`) | `a_has_no_eval` |
| A uses `require` of a file | **works without the guard: reads any file, leaks its content in the error** | host: refuse the `require` token before compiling (`check_source`) | `require_is_refused_by_the_host_check`; control: `control_require_reads_files_without_the_check` |
| A uses `syntax-rules` to reach `fs-read` | stopped | by construction: expansion is compiled in A's engine | `a_macro_cannot_reach_fs_read` |
| A uses `defmacro` | **works on Steel's engines: full escape**; stopped in the light engine | host: use `new_raw_no_kernel` (no kernel to run it in) | `defmacro_has_no_kernel_in_the_light_engine`; control: `control_defmacro_escapes_on_steel_engines_with_a_kernel` |
| A loads native code (FFI) | stopped | build: the `dylibs` feature is off | `ffi_is_not_compiled_in` |
| B gives A a closure that captured `fs-read` | **works without the guard: A reads the file** | host: only plain data crosses (`transfer`) | `a_closure_from_b_is_refused_by_the_host`; control: `control_a_captured_closure_from_b_is_authority` |
| A crashes the host with a panic | **works** | host: catch unwinds on every call, and discard the engine | `control_a_package_can_panic_the_host` |

**What the host has to do** (none of this is optional):

1. **Build each engine bottom-up.** Start from
   `Engine::new_raw_no_kernel()`, bind an allowlist of pure functions
   one by one, load our own prelude. Never start from `Engine::new()`
   or `Engine::new_sandboxed()`.
2. **Never register a module object** (`register_module`). It binds
   `%-builtin-module-<name>` to a module that is shared and writable
   across every engine on the thread.
3. **Refuse `require`** (and `require-builtin`, `#%require-dylib`,
   `defmacro`, `provide`) in package source, at the token level.
   `require` is a lexer keyword, so no macro can produce one that isn't
   in the source.
4. **Let only plain data cross between packages**: numbers, strings,
   symbols, characters, booleans, and lists and vectors of these,
   copied. No procedures, nothing mutable.
5. **Catch panics** around every call into a package, and throw that
   engine away afterwards: its state after an unwind is unknown.

**What can't be stopped in-process:**

- **A single allocation larger than the machine aborts ae.**
  `(make-vector 1099511627776 0)` asks for 16 TiB in one go, and Rust
  aborts the process on allocation failure
  (`tests/memory.rs`: `a_huge_single_allocation_aborts_the_host`, run
  in a child process: SIGABRT). Only primitives that check sizes
  first, or allocate fallibly, would prevent this, and Steel's don't.
- **A bug in Steel's VM is an escape.** The boundary is only as good as
  about 97,000 lines of Rust in `steel-core`, which has 252 `unsafe`
  sites in 21 files (`unsafe impl Send for Synchronizer` among them).
  The steel-core build also compiles in tcp, http and process modules.
  They aren't exposed, but they're in the binary.

**What surprised us:**

- `Engine::new_sandboxed()` is not a sandbox in our sense. It blocks
  opening files and drops tcp/http, but keeps `steel/process`: a
  package can `(spawn-process (command "touch" …))`.
- `defmacro` bodies run at compile time in a separate "kernel" engine
  that every engine except `new_raw_no_kernel` carries, and that kernel
  has `Engine::new`, `eval` and `command`. A macro that builds a full
  engine read our secret file from inside `Engine::new_raw()`, the
  engine with no primitives at all, and the contents came back in the
  compile error.
- `require` reads files with the host's authority, at compile time. A
  file that isn't Scheme still leaks: its first token comes back as
  "cannot reference an identifier before its definition: secret-token".
- **Closures look up globals by slot, in whichever engine runs them.**
  A's closure, called from B's code, resolved A's first global in B's
  table, where the same slot held `fs-read`. In the other direction, B's
  closure called from A silently ran A's function. Closures are
  capabilities, and they don't carry their environment with them.
- Steel's builtin modules are one shared object per thread
  (`thread_local!` statics, cloned by `Rc`). `#%module-add` on
  `%-builtin-module-steel/lists` replaced `car` for every engine
  created afterwards.
- Steel's standard prelude (`stdlib.scm`) can't load without
  `steel/meta`, which carries `eval`, `Engine::new`, `eval-file`,
  `set-env-var!` and file emitters. So the light tier needs its own
  prelude, and package authors lose much of Steel's standard library
  (structs, contracts, streams). This is a real cost for the
  people writing packages.
- Steel's licence is MIT OR Apache-2.0, not MPL-2.0 as ADR 0002 and
  ADR 0012 assumed. That's simpler for us; nothing else changes.

## Question 2: can a runaway package be interrupted?

**Partly.** Code running in the VM can be interrupted quickly and
cleanly. Memory has no limit in Steel, and one long primitive can't be
interrupted.

Steel's VM checks a flag before every instruction
(`ThreadStateController::interrupt`, `safepoint_or_interrupt` in
`vm.rs`). When the flag is set, the call returns an error. The host
arms a watchdog thread that sets the flag when the budget runs out
(`Package::with_budget`). Steel ships the same idea as
`steel_vm::interrupt::InterruptHandler`.

| Runaway | Result | Evidence |
|---|---|---|
| Infinite loop (`let loop`, mutual recursion in tail position) | interrupted; flag to return: median 27 µs, max 92 µs (release, 20 runs) | `tests/interrupt.rs`: `an_infinite_loop_is_interrupted_and_the_engine_survives`; `benches/cost.rs` |
| Deep recursion | **no recursion limit**: the VM stack lives on the heap (an exploratory run reached 824 MiB RSS in 500 ms). Interrupted by time (`deep_recursion_is_interrupted_by_time`), and by a memory budget the host adds (below) | `tests/interrupt.rs`, `tests/memory.rs` |
| Unbounded allocation in a loop | interrupted by a memory budget the host adds | `tests/memory.rs`: `a_memory_budget_stops_runaways` |
| One long primitive (`make-string` of 200 MB) | not interruptible: it runs to the end; in an exploratory release run the interrupt landed about 160 ms after the flag was set | `a_single_long_primitive_holds_the_interrupt_until_it_returns` |
| One allocation larger than the machine | aborts the process | `a_huge_single_allocation_aborts_the_host` |

After an interrupt, the engine still works: the next call in the same
package succeeds, with its definitions intact. Other packages are
unaffected, since each engine has its own flag
(`interrupting_one_package_leaves_the_other_running`). The host has to
clear the flag (`resume()`) after an interrupt, or the next call fails
at once. The interrupt comes back as a generic error with the text
"Interrupted by user", not a distinct error kind.

**A memory budget means writing it ourselves.** `src/meter.rs` wraps the
system allocator to count live bytes (`#[global_allocator]` in ae's
`main`) and polls the count every millisecond while a package runs.
When growth since the start of the call passes the budget, it sets
the interrupt flag. With a 64 MiB budget, deep recursion was stopped
at a peak of 112 MiB, and a loop allocating strings at 64 MiB. The
count covers the whole process, not one package. That's fine while ae
runs one package call at a time on one thread. Doing better would
need Steel to have a heap limit per engine.

## Question 3: what does Steel cost?

Measured on an Intel Core i7-13620H (16 threads), 15 GiB RAM, Linux
7.3.9, rustc 1.100.1, release build. Timings are medians; memory is
live heap, counted by the allocator. Run with `cargo bench -p
steel-spike --bench cost`; the ae measurement uses
`spikes/steel-spike/scripts/ae-startup.py`.

**Startup**

| | time | memory |
|---|---|---|
| ae today, `ae --no-config file.rs` to its first frame in a pseudo-terminal (20 runs) | 6.2 ms | 10.1 MiB peak RSS |
| one light engine (first one on a thread: 7.3 ms, which includes building Steel's module tables) | 1.4 ms | 3.1 MiB |
| ten light packages | 12.7 ms | 30.7 MiB |
| `Engine::new()`, Steel's full prelude, for reference | 101 ms | 13.0 MiB |

Ten packages would make ae's startup about three times as long
(+13 ms), and its memory about four times as large (+31 MiB). Steel's
full prelude is out of the question at startup (100 ms each).
Packages will have to load lazily, on the first command or event that
needs them.

**Per call:** host → Steel `(command x)` → host function → back:
0.17 µs by name, 0.12 µs with the function already looked up. That's
negligible next to a frame.

**A realistic call: minimap of 10,000 lines** (356,817 characters,
2,500 output rows of Braille cells, 2×4 dots each; the Steel and Rust
outputs are checked to be identical):

| | time |
|---|---|
| Rust | 1.26 ms |
| Steel, light engine | 161 ms |
| Steel, Steel's full engine | 161 ms |
| building the argument (10,000 strings into a Steel vector) | 0.7 ms |

Steel is about 130 times slower than Rust here. The full engine is no
faster, so the cost is the VM, not our allowlist. At 161 ms, a whole-file
minimap in Steel can't be recomputed on every keystroke. The pattern
that would work is the one the platform already assumes: the package
decides what to do, and the heavy work runs in a Rust primitive that
the host provides (here, a `minimap` built-in taking the visible range).

## Files

- `spikes/steel-spike/src/lib.rs`: the host, the light engine, the
  watchdog, `check_source` and `transfer`.
- `spikes/steel-spike/src/prelude.scm`: the light tier's prelude.
- `spikes/steel-spike/src/meter.rs`: the counting allocator and the
  memory watchdog.
- `spikes/steel-spike/src/minimap.rs`: the minimap, in Rust and in Steel.
- `spikes/steel-spike/tests/attacks.rs`: question 1 (22 tests).
- `spikes/steel-spike/tests/interrupt.rs`, `tests/memory.rs`: question 2.
- `spikes/steel-spike/benches/cost.rs`: question 3.
- `spikes/steel-spike/scripts/ae-startup.py`: ae's startup, for
  comparison.
