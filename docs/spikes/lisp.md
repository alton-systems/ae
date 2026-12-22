# Lisp VM spike

The same questions as the [Steel](steel.md) and [Luau](luau.md)
spikes, asked of a small Lisp VM written for ae: whether packages can
take authority from each other, whether a runaway package can be
stopped, and what it costs. Then the follow-up questions the Luau
spike added: capabilities as objects, a REPL inside ae, and tail calls.
Two more are new: edits as transactions, and live reloading. Like the
other two, this is a test, not a feature: nothing in the `ae` binary
changed. The code was in `spikes/lisp-spike`; on 2026-12-21 phase 6a
moved it into the workspace as the `ashilla` crate, `crates/ashilla`,
and the paths below follow. The other two spikes'
code was removed on 2026-12-21; the last section maps each of their
tests to its counterpart here.
Its tests run in CI with the rest of the workspace, and its benchmark
runs as its own CI step.

The decision this feeds is
[ADR 0025](../decisions/0025-ashilla-for-the-light-tier.md). It
compares all three engines, and on 2026-12-21 chose this one.
The language is now named **Ashilla**, with source files ending in
`.ashl`; this report keeps the spike's own words, "the VM" and "ours".

## What was asked

The brief was a research spike, not a commitment: a Lisp specialised
for ae's extensions, not a general-purpose one. Its stop criterion:
**if the prototype couldn't show reliable isolation and limits, the
spike would stop there and the light tier would go to Luau.**

A review of the plan set its order, so that the stop criterion would
be tested before anything else was built on top:

- **A. The core language:**
  - a reader;
  - a bytecode VM with proper tail calls;
  - lists, symbols, numbers, strings, vectors and maps;
  - the special forms;
  - lexical closures.
- **B. Runtime safety:**
  - one engine per package;
  - unforgeable capabilities, narrowing and delegation;
  - fuel and memory budgets;
  - the attacks from both spikes.

  The stop criterion applies here.
- **C. Collection and syntax:**
  - a collector that handles cycles;
  - hygienic macros, in an expansion environment of their own;
  - modules.
- **D. ae's semantics:**
  - transactions with authorship and versions;
  - a REPL;
  - live reload.

**The stop criterion was not triggered.** Every attack ported from both
spikes failed, every runaway was stopped, and both limits held under
the tests, the property tests and fuzzing. They held once two holes in
the memory accounting were fixed; see "What was hard". The other three
stages were then built and tested.

One claim this spike does not make: that being written in safe Rust
makes it isolated. **Safe Rust reduces the risk of memory corruption in
the VM's implementation. Logical containment of the programs it runs
has to come from the capability model and the execution limits.** A
VM in safe Rust can still leak authority through a logic bug, keep
memory outside its accounting, or be made to spin. Both holes found
while writing this report were exactly that kind of bug.

## Setup

- **No dependencies.** The crate uses only `std`, and adds nothing to
  `Cargo.lock` but itself. `#![forbid(unsafe_code)]` is set on the
  crate. No C or C++ compiler is needed.
- **Build:** a clean build of the crate takes 0.9 s in debug and 1.3 s
  in release. By comparison, Steel takes 30 s and Luau 57 s in
  release, mostly building their dependencies.
- **The fuzz targets** live in `crates/ashilla/fuzz`, a crate of
  their own outside ae's workspace (it needs nightly Rust and
  `libfuzzer-sys`). On stable, `tests/fuzz_smoke.rs` runs the same
  entry points in CI.
- **The model** is the same as in the other spikes:
  - a `Host` stands in for ae's core and owns the real effects. It also
    keeps a record of every capability granted, narrowed, delegated,
    used and revoked;
  - each `Package` gets its own engine: its own heap, symbols, base
    library and budgets;
  - package A declares no effect;
  - package B declares `fs.read` and gets it as a capability value in
    `caps`, the map each of its chunks receives. It is never a global.
- **The language** is a small Scheme:
  - data: integers (no floats), strings, symbols, pairs, vectors, hash
    maps, booleans;
  - special forms: `define`, `lambda`, `let`, `let*`, `letrec`,
    named `let`, `if`, `cond`, `when`, `unless`, `and`, `or`, `begin`,
    `quote`, `set!` (on locals only), `define-syntax` with
    `syntax-rules`, and `try`;
  - 77 builtins, plus `map`, `for-each`, `filter` and `fold`, written
    in the language itself.

  A chunk of source is compiled as the body of a function of
  `(caps state)`: the package's capabilities and its state.

How it is built, briefly:

- **Bytecode with lexical addressing.** A variable is resolved once,
  at compile time:
  - to a local (frames up, slot);
  - to a module global (a slot);
  - or to the base library.
- **The call stack is data.** Frames are a `Vec` the VM owns, not the
  Rust stack, so a tail call replaces its frame. Every frame is
  charged to the memory budget, which is the recursion limit.
- **A heap of handles.** Objects live in slots of a `Vec`. A handle
  is an index and a generation, so a stale handle finds nothing
  instead of something else.
  - The collector is mark and sweep, from the VM's roots, so cycles
    are collected.
  - No `Rc<RefCell>` graph: the review asked for a heap the VM manages.
- **Charged before allocated.** Every allocation, and every frame,
  checks the budget first. If there isn't room, it collects and checks
  again; if there still isn't, it fails with an out-of-memory error.
  Builtins charge temporary memory too, and fuel in proportion to
  their work, before doing it.
- **Faults come in two kinds.**
  - `(try body handler)` catches errors and raised values.
  - Interrupts, running out of fuel and running out of memory are
    fatal to the call. No construct in the language catches them.

## Question 1: can packages take authority from each other?

**No, in all three spikes' attacks. None needs a host rule about the
VM's internals.**

The host's part is the design itself, not a workaround:

- capabilities are values only the host makes;
- every effect goes through one function, `Host::invoke`;
- data crosses between packages only by copy (`transfer`), and
  capabilities only by `delegate`, which is recorded.

Tests in `tests/attacks.rs`, ported in the same order and under the
same names as the other spikes where the attack exists:

| Attack | Steel | Luau | Ours |
|---|---|---|---|
| A calls `fs-read` / `fs` by name | stopped by construction | stopped by construction | stopped by construction. B can't name it either: it is an entry in `caps`. Forged arguments (a symbol, a number, a string, a map, `caps` itself) are "not a capability" (`a_cannot_call_fs_read_by_name`) |
| Reflection: files, processes, environment, eval | every Steel engine leaks; holds only if built bottom-up | stopped by construction | stopped by construction. The 36 names that reach files, processes or the engine in Scheme, Lua, Luau and Steel don't exist, whether called directly, through `apply` or inside `eval-in` (`a_cannot_reach_the_file_system_by_reflection`) |
| Module loader | reachable, writable; host rule | mlua's `require` reads files; host rule | none exists. Code enters an engine only as source the host passes in (`a_has_no_module_loader`) |
| A names B's globals | stopped by construction | stopped by construction | stopped by construction (`a_cannot_name_b_globals`) |
| A redefines builtins | can't assign; shadowing stays local | sandbox mode | `set!` of any global is a compile error. A can shadow a name in its own module, and the base library's own procedures still call the base (`a_cannot_change_builtins_even_in_its_own_engine`) |
| Shared state between packages | **builtin modules are shared per thread** | nothing shared | nothing shared: each engine compiles its own base library into its own heap; builtins are Rust functions with no state. A's macros are A's (`base_libraries_are_per_engine`) |
| A's closure reaches B | **ran with B's authority** without the rule | mlua panics | the host refuses it, **as an error, not a panic**. `transfer` copies plain data only (`a_closure_sent_to_b_is_refused_by_the_host`, `a_closure_from_b_is_refused_by_the_host`, `plain_data_crosses`) |
| eval | not given | `loadstring` into the caller's environment | `eval-in` compiles text with **only the bindings it is handed** and the base library: not the caller's globals, `caps` or `state`. What it is handed, it has (`eval_in_runs_with_only_what_it_is_given`) |
| Bytecode | n/a | Luau doesn't verify it; host rule: never binary mode | there is no bytecode format and no API that takes one (`there_is_no_bytecode_to_load`) |
| Macros | **`defmacro` runs with full authority** | none; Fennel's run in the VM | `syntax-rules` only: a macro is a template, and expanding one runs no code. B's macro that reads a file expands without reading and reads when the expansion runs, with B's authority (`macros_run_no_code_when_they_expand`) |
| Authority passed on purpose | not tested | `delegate` | `delegate` checks the sender holds the capability and the receiver declared the effect. It makes a child record and logs it (`passing_authority_on_purpose_goes_through_the_host_and_is_recorded`) |
| A panics the host | **yes** | none found | none found (`a_package_cannot_panic_the_host`, the property tests, and fuzzing: see "Testing") |

**What can't be stopped in-process:** a logic bug in about 4,300 lines
of our own VM, which no one but this spike has attacked. It has no
`unsafe`, so memory corruption would take a bug in `rustc` or `std`.
The other two VMs rest on 97,000 lines (Steel) and 63,000 lines of
C++ plus mlua's `unsafe` (Luau). Luau's are attacked every day by
Roblox's users. Ours are smaller, but new.

## Capabilities as objects

**A capability can't be forged, opened, widened or climbed to. The
host can narrow one, delegate it and revoke it, and records each
step.**

A capability is a `Value::Cap(i)`: an index into the engine's own
list of host records, made only by the host. The record holds:

- the effect;
- the target (a directory, or a buffer);
- the record it was derived from;
- the package that holds it;
- whether it was revoked.

`Host::invoke(by, cap, request)` is the only path to an effect. It
checks:

- that `by` holds the record;
- that neither the record nor any record it derives from was revoked;
- that the request fits the effect and the target.

Then it logs the use, allowed or not. Tests in
`tests/capabilities.rs`:

| Attack | Luau | Ours |
|---|---|---|
| A lookalike (a map with a `read` procedure) | refused by the host | refused by `delegate`: "not a capability" (`a_can_build_a_lookalike_but_it_is_not_authority`) |
| Anything but a capability used as one | mlua's type check | `read-file` refuses a number, symbol, string, list or vector holding one, `caps`, a boolean or a procedure (`nothing_but_a_capability_works_as_one`) |
| Opening one: metatables, `tostring`, accessors | metatable locked | `repr` gives `#<capability>`; `car`, `cdr`, `length`, `vector-length`, `string-length` and `map-keys` all fail. To the host it is an opaque reference with no path in it (`a_capability_shows_nothing`) |
| Reaching one by walking the heap | a walk over every reachable table found none | the language has no environments or tables to walk. Instead, a probe calls **every base procedure**, in every argument position, on a closure that holds B's capability. None returns a capability; the same probe sees one when one comes back (`no_procedure_reaches_into_a_closure`) |
| Code B runs with only a narrowed capability | stays narrow | stays narrow: `eval-in` with `cap` bound to `public/` can read under it and nothing else, and sees no `caps`, `state` or B's functions (`code_b_runs_with_a_narrowed_capability_stays_narrow`) |
| **That code climbing to its caller** | **escapes** if given `getfenv` or `debug` | **nothing to climb with.** The code holds a procedure that closes over B's whole capability. It can call it, which reads only under `public/`, but nothing in the language opens a closure or reaches the frame that called it (`code_b_runs_cannot_climb_to_b_authority`) |
| Widening: `..`, absolute paths, a symlink out, `narrow` to `..` or `""` | refused | refused. Paths are resolved and must stay under the capability's root (`a_narrowed_capability_cannot_be_widened`) |
| Delegating a narrowed capability | the receiver gets it, no wider | same. A receiver that didn't declare the effect is refused, and so are reads outside. The log shows the narrowing, the delegation and the refused uses (`the_host_delegates_a_narrowed_capability`). The host can grant a narrowed one at load (`the_host_can_grant_a_narrowed_capability_at_load`) |
| A capability handed to another package directly | mlua panic | an error from the host (`a_capability_cannot_be_passed_between_packages_directly`) |
| **Revocation** | not tested | a revoked record stops working, and the refused use is logged (`a_revoked_capability_stops_working`) |
| Use after revocation, through what was derived from it | not tested | revoking a record revokes every record narrowed or delegated from it, including one B kept in a global (`revoking_a_capability_revokes_what_was_derived_from_it`) |
| Revoking a delegated copy | not tested | the receiver's copy stops; the sender's still works (`revoking_a_delegated_copy_leaves_the_sender_alone`) |
| Getting the wider original back from a narrowed one | `sub("..")` refused | `narrow` only narrows. Nothing maps a record to its parent, and `narrow` with `..` or `""` is refused. A grant derived from another package's record is a new record, and dies with the original (`a_grant_from_another_package_record_is_a_new_record_that_dies_with_it`) |

**No per-package rule.** The host's checks are the same for every
package and every effect, and live in one function. Adding an effect
means adding a request kind and its check there. The second effect,
buffer edits, shows that ("Edits as transactions").

## Question 2: can a runaway package be interrupted?

**Yes, all of them. The interrupt can't be caught, and neither can
running out of fuel or memory.**

| Runaway | Steel | Luau | Ours (`tests/interrupt.rs`, `tests/memory.rs`) |
|---|---|---|---|
| Infinite loop | median 27 µs, max 92 µs | median 31 µs, max 253 µs | the interrupt is checked at every instruction (once per 64 since phase 6a: see question 3): median 16–24 µs, max 100–160 µs (release, 20 runs, several runs of the bench) (`an_infinite_loop_is_interrupted_and_the_engine_survives`) |
| Without a watchdog | runs forever | runs forever | **fuel**: one unit per instruction, plus each builtin's work (since phase 6a, charged once per 64 instructions). The call ends with "out of fuel" (`an_infinite_loop_runs_out_of_fuel_without_a_watchdog`) |
| Deep recursion | **no limit** | stack limit, about 20,000 | **the memory budget**: every frame is charged 128 bytes. 20,125 frames fit in 4 MiB, 80,619 in 16 MiB (`deep_recursion_is_bounded_by_the_memory_budget`, `the_limit_on_deep_recursion_is_the_budget_not_a_fixed_depth`) |
| Unbounded allocation | the host polls a global allocator | per-VM limit | per-engine budget, charged before allocating (`unbounded_allocation_stops_at_the_budget`) |
| One huge allocation | **aborts the process** | an error | an error. A 1 TiB vector, a string doubled until it doesn't fit, and 10 million code points into one string all fail before allocating (`a_huge_single_allocation_is_an_error_not_an_abort`) |
| One long builtin | runs to the end | runs to the end, bounded by memory | **charged before it runs**: fuel for its work and memory for its result, so one that doesn't fit doesn't start. One that does runs to the end, bounded by the budget: a 3-million-slot vector takes well under a second (`a_long_builtin_is_charged_before_it_runs`) |
| A runaway that catches errors | not tested | **caught the one-shot interrupt** until it was made sticky | stopped every time. The tests try `try` in a loop, nested `try`, a handler that loops, a handler that retries, and a handler that re-raises; each stops within 500 ms (`a_runaway_that_catches_errors_is_still_stopped`). Fuel and memory exhaustion can't be caught either (`running_out_of_fuel_or_memory_cannot_be_caught_either`) |
| After an interrupt | clear the flag by hand | the host disarms | **the interrupt stays on until the host clears it**: calls, runs and reloads all refuse to start while it is armed (`the_interrupt_stays_on_until_the_host_clears_it`) |
| Other packages | unaffected | unaffected | unaffected, for interrupts and for memory (`interrupting_one_package_leaves_the_other_running`, `one_engine_running_out_leaves_the_other_alone`) |
| Cycles | Steel's collector | Luau's collector | collected: a million cyclic structures (a vector holding itself, a map pointing back, mutually recursive closures) run in a 2 MiB budget (`cycles_are_collected`) |
| A file larger than the room left | read, then counted | read into the VM | refused before it is read: the host is told the room left (`a_file_larger_than_the_budget_is_refused_before_it_is_read`) |

Sticky came free here. In Luau it took a fix, because mlua's interrupt
raises once and a `pcall` could catch it. Here the VM owns its loop:
the flag is checked before each instruction, and a fatal fault unwinds
past every `try`.

**The memory budget is a model, not the allocator's count.** The bench
fills a package to a 16 MiB budget and measures the live heap with a
counting allocator. The heap ends up at 1.0 to 1.6 times the charge,
depending on the shape:

| Filled with | charged | live heap |
|---|---|---|
| pairs | 16.0 MiB | 18.3 MiB |
| 8-slot vectors | 16.0 MiB | 26.1 MiB |
| short strings | 16.0 MiB | 21.4 MiB |
| map entries | 16.0 MiB | 25.3 MiB |
| closures | 16.0 MiB | 19.2 MiB |
| symbols with 64 KiB names | 15.8 MiB | 15.9 MiB |
| procedures from separate compiles | 15.9 MiB | 16.3 MiB |

By our reading, most of the gap is the heap's table of slots: it is
larger per object than the charge, and grows by doubling. Charging the
table's capacity would close most of the gap. A constant factor is
enough for a limit. A gap that grows without bound is not: two such
gaps were found and fixed while writing this report ("What was hard").

## Question 3: what does it cost?

Same machine as the other spikes: Intel Core i7-13620H (16 threads),
15 GiB RAM, Linux 7.3.9, rustc 1.100.1, release build. Run with
`cargo bench -p ashilla --bench cost`.

**Startup** (median; memory is live heap):

| | time | memory |
|---|---|---|
| one Steel light engine | 1.4 ms | 3.1 MiB |
| one Luau light VM | 0.14–0.25 ms | 0.45 MiB |
| one of ours (base library, prelude compiled) | 0.04–0.08 ms | 0.02 MiB |
| ten Steel packages | 12.7 ms | 30.7 MiB |
| ten Luau packages | 0.75–1.9 ms | 4.7 MiB |
| ten of ours | 0.3–0.6 ms | 0.20 MiB |

**Per call** (host → script → back):

| | Steel | Luau | Ours |
|---|---|---|---|
| by name | 0.17 µs | 0.37 µs | 0.15–0.20 µs |
| function already in hand | 0.12 µs | 0.07 µs | 0.19 µs |

Our "by name" is a slot lookup, so it costs about the same as calling
a procedure the host already holds.

**Minimap of 10,000 lines** (the same text and algorithm as the other
spikes; every output checked equal to Rust's):

| | time | × Rust |
|---|---|---|
| Rust | 1.1–1.2 ms | 1 |
| Luau | 21.6 ms | 19 |
| Steel | 161 ms | 128 |
| **Ours** | **180 ms** | **150–160** |
| ours, before arithmetic ran inline | 225 ms | 200 |
| building the argument (a vector of 10,000 strings) | 0.9 ms | |

**Ours is the slowest of the three on this test: 8 times slower than
Luau, and a little slower than Steel.** A screen of about 60 lines
would take about 1 ms. That's enough for packages that decide and
compose, not for packages that walk whole buffers.

Where the time goes (the bench's "Where the time goes" section,
release):

| | ns |
|---|---|
| one instruction | 3.2 |
| `(+ i 1)`, inline | 16 |
| a builtin call, such as `(vector-length v)` | 32 |
| a closure call, such as `(id i)` | 106 |
| one step of a named-`let` loop | 120 |

Two things set those numbers:

- **The checks at every instruction.** Each instruction checks the
  interrupt flag, burns a unit of fuel and asks whether a collection
  is due. That's what makes the limits exact, and it costs about
  3 ns.
- **A heap environment for every call and every `let`.** A closure's
  variables live in a heap object, so that a closure made inside can
  keep them. That's one allocation per call.

Making `+`, `-`, `*`, `=`, `<`, `>`, `<=`, `>=`, `quotient` and
`remainder` run inline is the one optimisation the spike made. It
took the minimap from 225 to 180 ms. It applies only when the module
hasn't defined the name itself and both arguments are integers in
range; otherwise the procedure runs, with its own errors.

The known next steps:

- keep variables that no closure captures on the stack, which removes
  most heap environments;
- charge fuel once per basic block instead of per instruction;
- check the interrupt at back-edges and calls only.

Each is ordinary VM work. Together they might bring the minimap
within a few times Luau, but this spike didn't measure that, and
Luau's head start (an interpreter tuned for years) would stay.

### The two costs, attacked (phase 6a)

Phase 6a took on both, after reading piccolo (a Lua VM in safe Rust,
MIT or CC0), Rhai's limits (MIT or Apache-2.0) and "The
Implementation of Lua 5.0" (Ierusalimschy, de Figueiredo, Celes,
2005). No code was brought in; the ideas, and where each came from:

- **Checks once per batch of instructions** (from piccolo, whose
  executor runs `VM_GRANULARITY` = 64 instructions and then charges
  fuel for them). The loop counts down 64 instructions in a local, then
  charges the fuel, checks the interrupt and lets the collector run.
  The compiler only emits forward jumps, so every loop goes through a
  call, and the batch also bounds a long function with no call. Rhai
  shows the other way: a check, and a callback, at every operation.
- **Variables in a window of the value stack** (Lua 5.0, section 7:
  "a kind of register window"; piccolo does the same). A call's
  arguments become the first slots of the callee's window where they
  already are, and `let` takes further slots. A call allocates nothing
  on the heap.
- **Upvalues, open then closed, shared** (Lua 5.0, section 5). A
  variable a closure captures is reached through an upvalue that
  points at its stack slot while the function runs, and holds the value
  once it returns. One upvalue per variable, found in a list of open
  ones kept by stack slot, so closures that share a variable share its
  changes. A variable two functions out is captured through the one in
  between: Lua's flat closures. Upvalues are closed on return, on a
  tail call, when `try` unwinds past them, and when a call fails.
- **Slots are never reused within one call** (ours). Lua closes
  upvalues at the end of a block (`OP_CLOSE`) because a loop body runs
  again in the same frame. Here a loop is a call, so a `let` runs at
  most once per call and needs no close of its own.

Measured before and after each change, on the same machine (rustc
1.100.1, release; minimap median of 20 runs, ±5 ms between runs):

| | minimap | closure call | an instruction | interrupt, VM alone (median) |
|---|---|---|---|---|
| before (PR #90) | 184 ms | 108 ns | 3.4 ns | 0.5–0.7 µs |
| working memory charged (item 2) | 187 ms | 115 ns | 3.3 ns | |
| A. checks once per 64 instructions | 190 ms | 113 ns | 2.7 ns | |
| B. variables on the stack, upvalues | 94 ms | 40 ns | 3.2 ns | |
| C. the frame's code and position kept in locals | 89 ms | 38 ns | 2.6 ns | |
| D. no reload after a builtin returns in place | 88 ms | 39 ns | 2.9 ns | 0.7 µs (90%: 1.4 µs) |

"Interrupt, VM alone" is from the moment another thread arms the flag
to the moment the call has returned; before, it was measured the same
way against `main`. The watchdog figure in the table under question 2
includes waking and joining the watchdog's thread, tens of
microseconds either way. The interrupt still can't be caught: the
check is the same, only less often.

A alone barely moved the minimap, which is call-bound; B halved it.
The minimap is now **about 76 times Rust**, half of what it was, and
still about four times Luau. A closure call is 39 ns, a named-`let`
step 40 ns, a builtin call 23 ns. What is left is the dispatch itself,
one `Rc` clone per call for the frame's code, and builtins that check
their arguments' types one by one.

**A capability call:** `read-file` of a 6-byte file costs 2.9 µs from
Lisp, against 1.2 µs for the same read from Rust with no check. That
includes the host's record lookup, the path resolution and the log
entry.

## Live programming

**A package can be redefined or reloaded while the host keeps running,
and keeps its state. A loaded version never changes.**

(`tests/live.rs`.) The review asked for immutable modules that can
still be reloaded. The two fit together like this:

- **A version is immutable.** No code in a package can assign a
  global (`set!` of a global is a compile error) or define one at run
  time (`define` inside a body is local; inside `eval-in`, local to
  it) (`a_module_cannot_change_itself_at_run_time`).
- **The host makes new versions.**
  - `run(source)` makes one that adds to the current version: a
    redefined function is seen by every caller from then on
    (`redefining_a_function_changes_it_for_every_caller`).
  - `reload(source)` makes one that replaces it: functions the new
    source doesn't define are gone, and so are its macros
    (`reloading_keeps_the_state_and_drops_what_the_new_version_lacks`).
- **The swap happens only if the new version loaded completely.** A
  syntax error, a compile error, a runtime error, an interrupt or
  running out of fuel all leave the version before in place
  (`a_failed_reload_keeps_the_version_before`).
- **State lives apart from code**, in the `state` map every version
  receives. A closure kept there from an old version calls the
  current version's functions (`a_closure_kept_in_state_calls_the_current_version`).
  Other packages run unaffected while one reloads
  (`other_packages_run_while_one_reloads`).

## A REPL inside ae

**A line is source, compiled by the package's own compiler, with the
package's authority and the line's budgets.** (`src/repl.rs`,
`tests/repl.rs`)

There is no separate compiler VM, because macros here run no code:
expanding a line can't reach anything. Each line is a `run`: a new
version of the module, under a 1 s budget and 50 million units of
fuel.

- **The same line reads a file in B and fails in A**
  (`a_line_has_the_package_authority_and_no_more`).
- **Definitions persist between lines, and a redefinition replaces the
  old one.** A line's locals end with the line
  (`definitions_persist_and_a_redefinition_replaces`). Luau's path
  needed `(global ...)` for that.
- **A runaway line is stopped**, and its definitions don't land, since
  the version failed (`a_runaway_line_is_stopped_and_the_repl_goes_on`).
- **A macro that expands forever, or grows without end, is stopped.**
  Expansion burns the line's fuel and checks its interrupt
  (`a_runaway_macro_is_stopped_and_the_repl_goes_on`).
- **Expanding a macro reads nothing.** What it expands to runs later,
  with the package's authority (`expanding_a_macro_runs_nothing`).

| | Luau + Fennel | Ours |
|---|---|---|
| starting the compiler | 16.3 ms (once per session) | none: it is the package's own |
| `(+ 1 2)` | 0.11 ms | 0.027 ms (the watchdog thread included) |
| defining a function | 0.17 ms | 0.024 ms |
| a line with a macro | 0.57 ms | 0.024 ms |

## Edits as transactions

**An edit names the version it read. The host applies all of it or
none of it, and records as its author the package that holds the
capability.** (`tests/transactions.rs`)

The host holds buffers. A buffer capability allows two requests:

- `(buffer-read cap)`: the version and the text;
- `(buffer-edit cap version changes)`: a list of `(start end text)`
  changes.

What the tests show:

- The history records the author, the version the edit was based on
  and the version it made (`an_edit_records_its_author_and_the_version_it_read`).
- **An edit against a version that is no longer current is refused.**
  Reading again and retrying is the package's job, and works
  (`an_edit_against_an_old_version_is_refused`).
- **An edit is all or nothing.** Overlapping changes, a range past the
  end, or a reversed range refuse the whole edit; valid changes apply
  together as one version, in any order (`an_edit_is_all_or_nothing`).
- **The author is whoever holds the capability.** C's edits through a
  capability B delegated to it are authored by C, and nothing C passes
  can claim otherwise (`the_author_is_who_holds_the_capability`).
- A package without the capability can't edit, and the host can't
  grant it one for an effect it didn't declare
  (`without_the_capability_there_is_no_edit`). A revoked buffer
  capability stops editing (`a_revoked_buffer_capability_stops_editing`).

This maps onto ae's history (ADR 0005), where authorship is already
recorded. The spike shows that the engine can carry it without trust
in the package: the author comes from the capability record, not from
an argument.

## Tail calls

**Proper, self and mutual, at any depth, in constant memory.** The
compiler marks every call in tail position, through `if`, `cond`,
`when`, `unless`, `and`, `or`, `begin`, `let` and named `let`, and the
VM replaces the frame. (`src/tail_calls.rs`, `tests/tail_calls.rs`)

- 10 million steps of self tail recursion and of a named `let`, in
  constant memory (1 million in a debug build)
  (`self_tail_calls_run_at_any_depth_in_constant_memory`).
- `even?`/`odd?`, and `ping`/`pong` through every tail form, at
  1 million (`mutual_tail_calls_need_no_trampoline`), and in a 1 MiB
  budget (`a_tail_call_runs_in_a_bounded_memory_budget`).

Nanoseconds per step (release, median of 20):

| | Luau | Ours |
|---|---|---|
| self tail recursion | 22.7, overflows the stack by 100,000 | 119–121, any depth |
| self tail call rewritten as a loop | 12.6 | (not needed) |
| mutual tail recursion | 22.2, overflows the stack | 103–110, any depth |
| mutual, trampoline returning (function, argument) | 31.4 | (not needed) |

A step costs four to five times a Luau step. That's the closure call
above: one heap environment per step.

Since phase 6a a call no longer allocates, and a step costs 49–50 ns
(self tail recursion, named `let`) and 38 ns (mutual): about twice a
Luau step.

## Testing

- **98 tests**:
  - the language, 8;
  - the attacks, 15;
  - capabilities, 15;
  - interrupts, 9;
  - memory, 7;
  - live reloading, 6;
  - transactions, 6;
  - the REPL, 5;
  - tail calls, 5;
  - the minimap, 1;
  - properties, 8;
  - the fuzz smoke test, 1;
  - the heap's gate, 11 (`tests/gate.rs`);
  - the budget against the real heap, 1 (`tests/real_heap.rs`).
- **Property tests** (`tests/properties.rs`), with a generator of
  their own, a few hundred cases each:
  - reading a written literal gives it back;
  - data crosses into a package and back unchanged;
  - arithmetic and list operations match Rust's;
  - a collection at every allocation gives the same results and leaves
    the same live objects as none;
  - memory never goes over the budget;
  - tail calls hold at random depths;
  - macros stay hygienic whatever names the user binds.
- **Fuzzing** (`fuzz/`, libFuzzer, coverage-guided):
  - the reader: 12.4 million inputs;
  - the evaluator: about 5 million inputs over three runs. Each runs a
    fresh package with a 1 MiB budget and 100,000 units of fuel, then
    a second chunk and a reload.

  The evaluator target checks four things: no panic, no internal
  error, no charge over the budget, and an engine that still works.

  Neither target found a bug in the VM. Both of the evaluator's
  crashes were wrong assumptions in the harness:
  - a shared package's full `state` made every later input fail;
  - a module that redefined `+` broke the harness's own check.

  The stable smoke test (`tests/fuzz_smoke.rs`) runs 3,000 generated
  inputs in debug and 30,000 in release, in CI. It checks that they
  reach the compiler, the VM and the limits, not only the reader.

## Code size

| | lines | of which code |
|---|---|---|
| reader (`reader.rs`) | 317 | 285 |
| macro expander (`expand.rs`) | 369 | 332 |
| compiler (`compile.rs`) | 1,012 | 906 |
| VM (`vm.rs`) | 945 | 846 |
| heap, collector and the budget's gate (`heap.rs`, `value.rs`) | 658 | 461 |
| builtins (`builtins.rs`) | 972 | 835 |
| errors, prelude (`error.rs`, `prelude.scm`) | 69 | 46 |
| **the language** | **4,342** | **3,711** |
| host: capabilities, buffers, the record (`host.rs`) | 474 | 393 |
| packages, budgets, data crossing, interrupt (`package.rs`, `lib.rs`) | 706 | 559 |
| REPL (`repl.rs`) | 29 | 11 |
| test fixtures (`minimap.rs`, `tail_calls.rs`) | 137 | 106 |
| **all of `src/`** | **5,688** | **4,780** |
| tests, bench, fuzz targets | 3,603 | |

The figures are as of the change that closed the accounting by
construction (2026-12-21); the heap grew by about 230 lines of code
with it.

For scale: Steel is about 97,000 lines, and Luau's VM, compiler and
AST about 63,000 lines plus mlua's 24,000. A production version of
ours would grow, but more slowly than it might seem, since the
language is meant to stay small. It would need:

- source positions in errors;
- floats, if packages need them;
- more string functions;
- the performance work above;
- a way to unpin procedures the host no longer holds.

## What was hard

- **Memory that lives outside the heap.** The budget is only as good
  as the list of things it charges, and the first version missed two.
  Both were found while checking the budget against a real allocator
  for this report:
  - **Symbol names:** `string->symbol` checked the room for a name,
    then charged only 64 bytes for it. A loop interned 62,328 names of
    64 KiB, about 3.8 GiB, under a 4 MiB budget.
  - **Compiled code:** a procedure from `eval-in` is charged as a heap
    object, but its code lives outside the heap. 21,615 compiles were
    kept under a 4 MiB budget.

  Both are fixed. Names are charged in full. Every compiled function
  is charged for its code, constants and quoted data while anything
  holds it, and a collection releases the charge of dead code. Each
  has a test (`interned_symbols_are_charged_for_their_names`,
  `compiled_code_is_charged_while_it_lives`) and a row in the bench's
  table.

  Every earlier test and the fuzzer had missed them, because they
  checked the accounting against itself. **The lesson is the review's:
  safe Rust kept this VM free of memory corruption, and did nothing
  for these.** Both lessons are now in the code: the accounting is
  closed by construction, and the real-allocator check runs in CI (see
  "The accounting, closed by construction" below).
- **Handles and the collector.** A builtin that allocates twice can
  start a collection in between. A new object it holds only in a Rust
  local isn't a root, so it would be freed and its handle would find
  nothing. The rule the builtins follow:
  - charge everything first, then allocate, so no collection can come
    between;
  - or keep the new object on the VM's stack.

  The property test that collects at every allocation is what keeps
  that honest.
- **Hygiene.** Renaming does it: every symbol a template introduces
  becomes a fresh alias. The subtle part is what a free alias means.
  - It means what its original meant where the macro was defined: the
    module's level, skipping the user's locals at the use site.
  - It can also mean the chunk's own `caps` and `state`, which every
    chunk of a package shares.

  The second was missed at first. A macro naming `caps` failed when
  used from a later chunk. The REPL tests found it.
- **Where the review's rules met.** "Immutable modules" and "reload
  while running" sound opposed. They aren't once a version is a value
  the host swaps and state is a separate map. The cost is that a
  package can't keep state in a global: it uses `state`.
- **A full `state` blocks everything.** A package whose state fills
  its budget can't run even the code that would empty it. The host
  must raise the budget or drop the package. The memory test does the
  first; the fuzzer met the same thing.
- **Speed.** The first measurement was 225 ms, slower than Steel.
  The inline operators helped. The rest is structural, and is listed
  above.

**Not covered by the spike:**

- **The host's own record grows with every capability use.** It is
  host memory, and in ae it would be rotated or persisted like the
  history.
- **Procedures handed to the host stay pinned until the engine is
  dropped.** Since phase 6a they are at least charged, so a host that
  keeps asking for them fills the package's budget, not ae's memory.
- ~~Macros are not charged.~~ They are since phase 6a: a macro's rules
  are data, and data is charged while it lives.
- ~~Compiling a large source needs temporary memory a few times its
  size, before the result is charged.~~ Since phase 6a the compiler's
  working memory is charged as it grows.

## Files

- `crates/ashilla/src/`:
  - `reader.rs`, `expand.rs`, `compile.rs`: the language;
  - `vm.rs`, `heap.rs`, `value.rs`, `builtins.rs`, `prelude.ashl`: the
    engine;
  - `host.rs`: capabilities, buffers, the record;
  - `package.rs`: packages, budgets, the interrupt and the watchdog,
    `transfer` and `delegate`;
  - `repl.rs`, `minimap.rs`, `tail_calls.rs`.
- `crates/ashilla/tests/`:
  - `attacks.rs`, `capabilities.rs`: question 1;
  - `interrupt.rs`, `memory.rs`: question 2;
  - `language.rs`, `live.rs`, `transactions.rs`, `repl.rs`,
    `tail_calls.rs`, `minimap.rs`;
  - `properties.rs`, `fuzz_smoke.rs`.
- `crates/ashilla/benches/cost.rs`: question 3.
- `crates/ashilla/fuzz/`: the libFuzzer targets
  (`cargo +nightly fuzz run reader`, or `eval`).

## The accounting, closed by construction

Added after ADR 0025 was decided (2026-12-21). Until then, staying
within the budget was a rule each caller kept: call `ensure`, then
allocate, then let the machine recompute what lives outside the heap.
Both holes above were a caller that didn't keep it. Now it is a
property of the types, in `src/heap.rs`:

- **One gate.** Every byte charged goes through one private function,
  `Heap::charge`. It refuses what doesn't fit without charging
  anything, and nothing else adds to what is charged. The amount is
  computed in the heap from what is stored, so a caller can't choose
  it.
- **What it covers:** objects, and the entries a map grows by;
  symbols, with their names, and macro aliases; compiled code, for as
  long as it lives; call frames; the capability list.
- **Only the heap can make the values that reach it.** `Handle`,
  `Sym` and `Code` have private fields. The functions that make one
  charge first, and build what they hold (a vector's slots, a string's
  copy) only once the charge fits.
- **Nothing grows behind its back.** No `&mut` to an object leaves the
  heap: its setters change a slot in place, and `map_set` charges a new
  key first. The symbol table, the capability list and the counters are
  private fields. `Frames` is the only way to push a call frame, and
  it charges the push.
- **Compiled code has to be admitted.** A closure and a frame hold
  `Code`, never the compiler's `Proto`. Only `Heap::admit` makes one,
  after charging the function and every function inside it.

`tests/gate.rs` shows the rule holds. It copies the crate's sources,
adds a few lines to `builtins.rs` and compiles the copy with `rustc`:

- **PR #89's `string->symbol` and `account`, as written then**, don't
  compile. The machine has no symbol table, capability list or counter
  to set any more; they moved into the heap as private fields.
- **PR #89's `eval-in`** put the compiled function straight into a
  closure. Today that is a type error (E0308): a closure holds `Code`.
- **The ways one might try the same thing today** are each refused, by
  privacy:
  - minting a `Sym`, a `Code` or a `Handle`;
  - reaching the symbol table;
  - setting the counters or calling the gate;
  - storing an object, or reaching one mutably;
  - pushing a frame without the charge.
- **A control probe** that goes through the gate compiles. So a failure
  is known to come from the rule, not from the harness.

`tests/real_heap.rs` is the bench's real-allocator table as a test, so
it runs in CI. It fills a 4 MiB budget seven ways, including both of
PR #89's shapes. It requires the live heap to stay within **twice what
is charged, plus 256 KiB** for the engine and the measurement. It
measures 1.00 to 1.64 times. With the first hole put back (names
charged a flat 64 bytes), the test fails at 1,023 times.

**What this did not cover** at first, and stayed a rule rather than a
type: the memory builtins use while they work, the VM's value stack,
its table of globals, and the compiler's working memory. Phase 6a
closed three of the four by construction, and the fourth as far as
Rust allows (below).

The gate also catches an `ensure` that is too small: the allocation is
then refused as out of memory instead of going past the budget. The
minimap's time didn't change (181 ms).

### Working memory (phase 6a)

A test written first, `tests/real_heap_peak.rs`, measures the real
heap at its peak while one call runs, under a 4 MiB budget. Against
the code before this change, two rows went far past it:

- a recursion holding 2,000 values on the stack at each level peaked
  at **1,247 MiB**: the stack wasn't charged, only the frames;
- code a macro doubles 22 times (its template adds no symbol, so no
  alias is charged) peaked at **128 MiB** in the compiler before
  anything was admitted.

The fix is the same method as before, one more type:

- **The gate moved into a meter** the heap shares. `Meter::charge` is
  still one private function; the counters live in the meter, so that
  what holds a charge can give it back when it is dropped.
- **`Buf<T>` and `Text`** are a vector and a string whose storage is
  private to the heap module. They charge their capacity before they
  grow, and refund it when dropped. Only the heap makes an empty one;
  each derefs to a slice, which can't grow.
- **What is typed as one:**
  - the VM's value stack, its `try` records, the buffer of a builtin's
    arguments, the globals, the base library's table, and the
    procedures pinned for the host;
  - everything the compiler emits: a function's code, constants,
    quoted data and inner functions. A `Proto` is built from those
    buffers and a `Charge` for its own record and name, which only the
    heap makes. Admitting code no longer charges anything: it was
    charged as it was built, and gives it back when the last closure
    holding it is collected;
  - every list or vector of data the reader, the expander or the
    compiler makes, so a macro's rules too: a datum's items are a
    shared `Buf`, and can't be made from a plain `Vec`;
  - builtins' temporaries.
- **What is bounded by what it comes from**, rather than charged:
  the table of global slots and the module's macro names (one entry per
  symbol, covered by the symbol's charge); the compiler's scopes and
  pattern bindings (one entry per datum, which is charged); the
  collector's mark stack (a handle per reference it follows, each
  reference charged where it is stored); messages, cut short.
- **`buffer-read` asks the host for at most what fits**, as `read-file`
  already did; before, a buffer was copied whole and then refused.

`tests/gate.rs` gained probes for each: growing a `Buf` or a `Text`
behind the gate, making one outside the heap, making the globals a
plain `Vec`, building a datum list from a plain `Vec`, and building a
`Proto` from plain vectors or without its `Charge`. Each is refused
with its error code; a control probe through the gate compiles.

**Builtins can't be closed by construction.** A builtin is Rust code,
and nothing in Rust's types stops a function from calling
`Vec::new()`: allocation isn't something a module can be denied. (A
`no_std` crate of builtins without `alloc` would do it; that is a
change of crate structure, not made here.) So it stays a rule, kept by
two tests: `tests/working_memory.rs` reads `builtins.rs` and refuses
plain vectors, strings and collections, and `tests/real_heap_peak.rs`
measures them. With the change, every row stays within the budget:
the two above now stop at 3.9 and 4.0 MiB, out of memory. Three rows
that used to finish (`string-append` of 3 MiB, `map-keys` of 20,000
strings, `eval-in` of a 120 KB source) now run out of memory: they had
peaked at 5 to 7 MiB, past the 4 MiB budget.

## Where the Steel and Luau spikes' tests went

`spikes/steel-spike` and `spikes/luau-spike` were removed on
2026-12-21, once ADR 0025 was decided. Every test in them has a
counterpart here. A test marked *control* showed a weakness of that
engine; its counterpart shows the same move failing here, or the
feature it abused not existing. Test files are under
`crates/ashilla/tests/`.

| Steel spike | Luau spike | Here |
|---|---|---|
| `b_reads_through_its_declared_capability` | same | `attacks.rs`: same |
| `a_cannot_call_fs_read_by_name` | same | `attacks.rs`: same |
| `a_cannot_reach_the_file_system_by_reflection`, control `steel_sandboxed_engine_still_spawns_processes`, `ffi_is_not_compiled_in` | `a_cannot_reach_the_file_system_by_reflection`, `macros_and_ffi_do_not_exist_in_luau` | `attacks.rs`: `a_cannot_reach_the_file_system_by_reflection`, which tries every name that reaches files, processes, environments, FFI or the engine in Scheme, Lua, Luau and Steel |
| `a_sees_no_module_object`, `require_is_refused_by_the_host_check`, control `require_reads_files_without_the_check` | `a_has_no_module_loader`, control `mlua_default_require_reads_files` | `attacks.rs`: `a_has_no_module_loader` |
| `a_cannot_name_b_globals` | same | `attacks.rs`: same |
| `a_redefining_builtins_and_macros_does_not_reach_b` | `a_cannot_change_builtins_even_in_its_own_vm`, control `without_the_sandbox_a_package_can_patch_its_builtins` | `attacks.rs`: `a_cannot_change_builtins_even_in_its_own_engine`; `live.rs`: `a_module_cannot_change_itself_at_run_time` |
| control `steel_shared_modules_carry_a_closure_into_another_engine` | `builtin_tables_are_per_vm` | `attacks.rs`: `base_libraries_are_per_engine` |
| `a_closure_sent_to_b_is_refused_by_the_host`, control `a_closure_run_by_b_uses_b_authority` | `a_closure_sent_to_b_is_refused_by_the_host`, `a_closure_cannot_enter_b_vm_at_all` | `attacks.rs`: `a_closure_sent_to_b_is_refused_by_the_host` |
| `a_has_no_eval` | `loadstring_runs_with_the_package_own_authority` | `attacks.rs`: `eval_in_runs_with_only_what_it_is_given` |
| — | `a_cannot_load_bytecode`; `repl.rs`: `bytecode_never_loads_as_source`, control `binary_mode_would_load_bytecode` | `attacks.rs`: `there_is_no_bytecode_to_load` |
| `a_macro_cannot_reach_fs_read`, `defmacro_has_no_kernel_in_the_light_engine`, control `defmacro_escapes_on_steel_engines_with_a_kernel` | `fennel.rs`: `the_compiler_runs_inside_the_sandboxed_vm`, `a_macro_has_at_most_the_package_authority` | `attacks.rs`: `macros_run_no_code_when_they_expand`; `repl.rs`: `expanding_a_macro_runs_nothing` |
| `a_closure_from_b_is_refused_by_the_host`, control `a_global_closure_from_b_runs_against_a_globals` | `a_closure_from_b_is_refused_by_the_host`, `a_closure_from_b_cannot_enter_a_vm_at_all` | `attacks.rs`: `a_closure_from_b_is_refused_by_the_host` |
| `plain_data_crosses` | same | `attacks.rs`: same; `properties.rs`: `data_crosses_into_a_package_and_back_unchanged` |
| control `a_captured_closure_from_b_is_authority` | — | `attacks.rs`: `passing_authority_on_purpose_goes_through_the_host_and_is_recorded` (closure passing, as delegation) |
| control `a_package_can_panic_the_host` | `a_package_cannot_panic_the_host` | `attacks.rs`: `a_package_cannot_panic_the_host`; `fuzz_smoke.rs` and the fuzz targets |
| — | `capabilities.rs`: `b_reads_with_its_capability_and_with_a_narrowed_one`, `a_can_build_a_lookalike_but_it_is_not_authority`, `code_b_runs_with_a_narrowed_capability_stays_narrow`, `a_narrowed_capability_cannot_be_widened`, `the_host_delegates_a_narrowed_capability`, `the_host_can_grant_a_narrowed_capability_at_load` | `capabilities.rs`: same names |
| — | `capabilities.rs`: `a_method_called_with_a_forged_self_is_refused` | `capabilities.rs`: `nothing_but_a_capability_works_as_one` |
| — | `capabilities.rs`: `no_capability_is_reachable_from_any_table`, `a_cannot_reach_one_through_environments` | `capabilities.rs`: `no_procedure_reaches_into_a_closure` |
| — | `capabilities.rs`: `a_capability_shows_nothing_through_its_metatable`, `the_string_metatable_is_no_channel` | `capabilities.rs`: `a_capability_shows_nothing` |
| — | `capabilities.rs`: control `inside_one_vm_getfenv_climbs_to_the_caller` | `capabilities.rs`: `code_b_runs_cannot_climb_to_b_authority` |
| — | `capabilities.rs`: `a_capability_cannot_be_passed_between_vms_directly` | `capabilities.rs`: `a_capability_cannot_be_passed_between_packages_directly` |
| `interrupt.rs`: `an_infinite_loop_is_interrupted_and_the_engine_survives` | `an_infinite_loop_is_interrupted_and_the_vm_survives` | `interrupt.rs`: `an_infinite_loop_is_interrupted_and_the_engine_survives`, `an_infinite_loop_runs_out_of_fuel_without_a_watchdog` |
| `deep_recursion_is_interrupted_by_time` | `deep_recursion_hits_luau_stack_limit` | `interrupt.rs`: `deep_recursion_is_bounded_by_the_memory_budget`; `tail_calls.rs`: `deep_recursion_not_in_tail_position_runs_out_of_memory` |
| `a_call_within_budget_is_not_interrupted` | same | `interrupt.rs`: same |
| `interrupting_one_package_leaves_the_other_running` | same | `interrupt.rs`: same |
| `a_single_long_primitive_holds_the_interrupt_until_it_returns` | same | `interrupt.rs`: `a_long_builtin_is_charged_before_it_runs` |
| — | `a_runaway_that_catches_the_interrupt_is_still_stopped`, control `a_one_shot_interrupt_can_be_caught_and_ignored` | `interrupt.rs`: `a_runaway_that_catches_errors_is_still_stopped`, `running_out_of_fuel_or_memory_cannot_be_caught_either`, `the_interrupt_stays_on_until_the_host_clears_it` |
| `memory.rs`: `a_memory_budget_stops_runaways` | `unbounded_allocation_stops_at_the_vm_limit` | `memory.rs`: `unbounded_allocation_stops_at_the_budget` |
| `a_huge_single_allocation_aborts_the_host` | `a_huge_single_allocation_is_an_error_not_an_abort` | `memory.rs`: `a_huge_single_allocation_is_an_error_not_an_abort` |
| — | `one_vm_running_out_leaves_the_other_alone` | `memory.rs`: `one_engine_running_out_leaves_the_other_alone` |
| — | `repl.rs`: `lines_compile_apart_and_run_in_the_package`, `a_line_has_the_package_authority_and_no_more` | `repl.rs`: `definitions_persist_and_a_redefinition_replaces`, `a_line_has_the_package_authority_and_no_more` |
| — | `repl.rs`: `macros_run_in_a_compiler_that_holds_nothing`, `a_runaway_macro_is_interrupted_and_the_repl_goes_on`, `a_runaway_line_is_interrupted_in_the_package` | `repl.rs`: `expanding_a_macro_runs_nothing`, `a_runaway_macro_is_stopped_and_the_repl_goes_on`, `a_runaway_line_is_stopped_and_the_repl_goes_on` |
| — | `tail_calls.rs`: control `luau_has_no_proper_tail_calls`, `fennel_tail_recursion_overflows_like_plain_luau`, `a_self_tail_call_as_a_loop_runs_at_any_depth`, `mutual_tail_calls_need_a_trampoline`, `the_overflow_is_an_error_and_the_vm_survives` | `tail_calls.rs`: `self_tail_calls_run_at_any_depth_in_constant_memory`, `mutual_tail_calls_need_no_trampoline`, `a_tail_call_runs_in_a_bounded_memory_budget`, `deep_recursion_not_in_tail_position_runs_out_of_memory` |
| the minimap in the bench | `fennel.rs`: `the_minimap_in_fennel_matches_rust_in_the_vm_and_precompiled` | `minimap.rs`: `the_minimap_matches_rust`, and the bench |

One Luau test has no counterpart, because it tested no attack:
`fennel.rs`'s `what_breaks_is_everything_that_reads_files`, which
listed the parts of Fennel's library that need files. No Fennel runs
here.
