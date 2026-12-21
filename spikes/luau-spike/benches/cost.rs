//! Question 3 on Luau: what does it cost? The same measurements as
//! `spikes/steel-spike/benches/cost.rs`, plus Fennel.
//!
//! Run with `cargo bench -p luau-spike --bench cost`; `--quick` (CI)
//! does fewer repetitions. Memory is live heap, counted by a wrapping
//! global allocator (mlua allocates through Rust's allocator).

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use luau_spike::fennel::{compile, package_with_fennel};
use luau_spike::minimap::{FENNEL_MINIMAP, LUAU_MINIMAP, minimap, sample_text};
use luau_spike::repl::Repl;
use luau_spike::tail_calls::{
    FENNEL_MUTUAL, FENNEL_SELF, LUAU_MUTUAL_STEPS, LUAU_MUTUAL_THUNKS, LUAU_SELF_AS_LOOP,
};
use luau_spike::{Effect, Host, Package, light_vm};
use mlua::{Function, Table};

static LIVE: AtomicIsize = AtomicIsize::new(0);

struct CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        }
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if !new.is_null() {
            LIVE.fetch_add(
                new_size as isize - layout.size() as isize,
                Ordering::Relaxed,
            );
        }
        new
    }
}

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

fn median(mut xs: Vec<Duration>) -> Duration {
    xs.sort();
    xs[xs.len() / 2]
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn startup<T>(label: &str, runs: usize, make: impl Fn() -> T) {
    let mut times = Vec::with_capacity(runs);
    let mut bytes = Vec::with_capacity(runs);
    for _ in 0..runs {
        let before = LIVE.load(Ordering::Relaxed);
        let started = Instant::now();
        let made = make();
        times.push(started.elapsed());
        bytes.push(LIVE.load(Ordering::Relaxed) - before);
        drop(black_box(made));
    }
    bytes.sort();
    println!(
        "| {label} | {:.2} ms | {:.2} ms | {:.2} MiB |",
        ms(times[0]),
        ms(median(times)),
        bytes[bytes.len() / 2] as f64 / (1024.0 * 1024.0),
    );
}

fn time_minimap(
    runs: usize,
    f: &Function,
    mut arg: impl FnMut() -> Table,
) -> (Duration, Vec<String>) {
    let mut times = Vec::new();
    let mut out = Vec::new();
    for _ in 0..runs {
        let a = arg();
        let started = Instant::now();
        out = f.call::<Vec<String>>(a).unwrap();
        times.push(started.elapsed());
    }
    (median(times), out)
}

fn main() {
    let quick = std::env::args().any(|a| a == "--quick");
    let runs = if quick { 3 } else { 20 };
    let calls = if quick { 10_000 } else { 200_000 };
    let host = Host::new(std::env::temp_dir());

    println!("## Machine\n");
    println!(
        "{} cores, {}, {} build, {}\n",
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(0),
        std::env::consts::ARCH,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        light_vm().load("return _VERSION").eval::<String>().unwrap(),
    );

    println!("## Startup\n");
    println!("| what | first | median | live heap (median) |");
    println!("|---|---|---|---|");
    startup("light VM (safe stdlib, sandboxed)", runs, || {
        Package::load("p", &[], "", &host).unwrap()
    });
    startup("ten light packages", runs, || {
        (0..10)
            .map(|i| {
                Package::load(&format!("p{i}"), &[], "function f(x) return x end", &host).unwrap()
            })
            .collect::<Vec<_>>()
    });
    startup("one package with Fennel's compiler loaded", runs, || {
        package_with_fennel("f", &[], &host).unwrap()
    });

    println!("\n## Per call\n");
    let p = Package::load("echo", &[], "", &host).unwrap();
    p.lua
        .globals()
        .raw_set(
            "host_echo",
            p.lua.create_function(|_, x: i64| Ok(x + 1)).unwrap(),
        )
        .unwrap();
    // `host_echo` is set on the sandbox's own environment, where the
    // package's globals live.
    p.run("function command(x) return host_echo(x) end")
        .unwrap();
    let by_name = {
        let started = Instant::now();
        for i in 0..calls {
            black_box(p.call("command", i as i64).unwrap());
        }
        started.elapsed() / calls as u32
    };
    let f: Function = p.lua.globals().get("command").unwrap();
    let by_value = {
        let started = Instant::now();
        for i in 0..calls {
            black_box(f.call::<i64>(i as i64).unwrap());
        }
        started.elapsed() / calls as u32
    };
    println!("host → Luau `command(x)` → host `host_echo` → back, {calls} calls:\n");
    println!("| call | per call |");
    println!("|---|---|");
    println!(
        "| by name (global lookup + call) | {:.2} µs |",
        by_name.as_secs_f64() * 1e6
    );
    println!(
        "| by value (`Function::call`) | {:.2} µs |",
        by_value.as_secs_f64() * 1e6
    );

    println!("\n## Minimap of 10,000 lines\n");
    let lines = sample_text(10_000);
    let chars: usize = lines.iter().map(|l| l.len()).sum();
    let expected = minimap(&lines);
    let rust = median(
        (0..runs)
            .map(|_| {
                let started = Instant::now();
                black_box(minimap(black_box(&lines)));
                started.elapsed()
            })
            .collect(),
    );

    let luau = Package::load("mm", &[], LUAU_MINIMAP, &host).unwrap();
    let luau_fn: Function = luau.lua.globals().get("minimap").unwrap();
    let mut convert = Vec::new();
    let make_arg = |lua: &mlua::Lua| {
        let started = Instant::now();
        let t = lua
            .create_sequence_from(lines.iter().map(|s| s.as_str()))
            .unwrap();
        (t, started.elapsed())
    };
    let (luau_time, out) = time_minimap(runs, &luau_fn, || {
        let (t, d) = make_arg(&luau.lua);
        convert.push(d);
        t
    });
    assert_eq!(out, expected, "Luau and Rust minimaps differ");

    // The same Luau, loaded the way `fennel.eval` loads what it
    // compiles: `loadstring` then `setfenv`. Luau turns off its
    // builtin fast paths in an environment touched by setfenv.
    let fenv = Package::load("mm-setfenv", &[], "", &host).unwrap();
    fenv.lua
        .globals()
        .set("src", format!("{LUAU_MINIMAP} return minimap"))
        .unwrap();
    let fenv_fn = fenv
        .run("local f = loadstring(src) setfenv(f, getfenv(1)) return f()")
        .unwrap()
        .as_function()
        .unwrap()
        .clone();
    let (fenv_time, out) = time_minimap(runs, &fenv_fn, || make_arg(&fenv.lua).0);
    assert_eq!(out, expected, "Luau (setfenv) and Rust minimaps differ");

    let fnl = package_with_fennel("mm-fnl", &[], &host).unwrap();
    fnl.lua.globals().set("src", FENNEL_MINIMAP).unwrap();
    let fnl_fn = fnl
        .run("return fennel.eval(src)")
        .unwrap()
        .as_function()
        .unwrap()
        .clone();
    let (fnl_time, out) = time_minimap(runs, &fnl_fn, || make_arg(&fnl.lua).0);
    assert_eq!(out, expected, "Fennel and Rust minimaps differ");

    let compile_started = Instant::now();
    let compiled = compile(FENNEL_MINIMAP).unwrap();
    let compile_time = compile_started.elapsed();
    let pre = Package::load("mm-pre", &[], "", &host).unwrap();
    let pre_fn = pre.run(&compiled).unwrap().as_function().unwrap().clone();
    let (pre_time, out) = time_minimap(runs, &pre_fn, || make_arg(&pre.lua).0);
    assert_eq!(out, expected, "precompiled Fennel and Rust minimaps differ");

    println!(
        "{} lines, {chars} characters, {} output rows; all outputs identical.\n",
        lines.len(),
        lines.len().div_ceil(4)
    );
    println!("| implementation | median |");
    println!("|---|---|");
    println!("| Rust | {:.3} ms |", ms(rust));
    println!("| Luau | {:.3} ms |", ms(luau_time));
    println!(
        "| Luau, loaded with loadstring + setfenv | {:.3} ms |",
        ms(fenv_time)
    );
    println!(
        "| Fennel, compiled in the package's VM | {:.3} ms |",
        ms(fnl_time)
    );
    println!(
        "| Fennel, compiled by the host, loaded as Luau | {:.3} ms |",
        ms(pre_time)
    );
    println!(
        "| Luau: building the argument table | {:.3} ms |",
        ms(median(convert))
    );
    println!(
        "| Fennel: compiling the minimap (fresh compiler VM included) | {:.3} ms |",
        ms(compile_time)
    );
    println!(
        "\nLuau / Rust: {:.0}x; Fennel / Rust: {:.0}x",
        ms(luau_time) / ms(rust),
        ms(fnl_time) / ms(rust)
    );

    println!("\n## Capability call\n");
    let dir = std::env::temp_dir().join(format!("luau-spike-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("note.txt"), "a note").unwrap();
    let reader = Package::load(
        "reader",
        &[Effect::FsRead],
        "local fs = (...).fs function note() return fs:read('note.txt') end",
        &Host::new(&dir),
    )
    .unwrap();
    let note: Function = reader.lua.globals().get("note").unwrap();
    let read_calls = calls / 10;
    let started = Instant::now();
    for _ in 0..read_calls {
        black_box(note.call::<String>(()).unwrap());
    }
    let per_read = started.elapsed() / read_calls as u32;
    let started = Instant::now();
    for _ in 0..read_calls {
        black_box(std::fs::read_to_string(dir.join("note.txt")).unwrap());
    }
    let per_rust_read = started.elapsed() / read_calls as u32;
    println!("| what | per call |");
    println!("|---|---|");
    println!(
        "| `fs:read` of a 6-byte file from Luau (method on the capability, path check, read) | {:.2} µs |",
        per_read.as_secs_f64() * 1e6
    );
    println!(
        "| the same read from Rust, no check | {:.2} µs |",
        per_rust_read.as_secs_f64() * 1e6
    );

    println!("\n## REPL\n");
    let repl_started = Instant::now();
    let repl = Repl::new(&host).unwrap();
    let repl_start = repl_started.elapsed();
    let target = Package::load("target", &[], "", &host).unwrap();
    let line_times = |line: &str| {
        median(
            (0..runs)
                .map(|_| {
                    let started = Instant::now();
                    black_box(repl.eval(line, &target).unwrap());
                    started.elapsed()
                })
                .collect(),
        )
    };
    let simple = line_times("(+ 1 2)");
    let defun = line_times(r#"(global greet (fn [n] (.. "hi " n)))"#);
    let with_macro =
        line_times("(macro twice [x] `(do ,x ,x)) (var n 0) (twice (set n (+ n 1))) n");
    println!("| what | median |");
    println!("|---|---|");
    println!(
        "| starting the compiler VM (once per session) | {:.2} ms |",
        ms(repl_start)
    );
    println!(
        "| `(+ 1 2)`: compile, cross, load, run | {:.3} ms |",
        ms(simple)
    );
    println!("| defining a function | {:.3} ms |", ms(defun));
    println!("| a line with a macro | {:.3} ms |", ms(with_macro));

    println!("\n## Tail calls\n");
    let tail_pkg = Package::load("tail", &[], "", &host).unwrap();
    let load_fn = |luau: &str| tail_pkg.run(luau).unwrap().as_function().unwrap().clone();
    let self_rec = load_fn(&compile(FENNEL_SELF).unwrap());
    let self_loop = load_fn(LUAU_SELF_AS_LOOP);
    let mutual = load_fn(&compile(FENNEL_MUTUAL).unwrap());
    let thunks = load_fn(LUAU_MUTUAL_THUNKS);
    let steps = load_fn(LUAU_MUTUAL_STEPS);
    let per_step = |f: &Function, n: i64| {
        let t = median(
            (0..runs)
                .map(|_| {
                    let started = Instant::now();
                    black_box(f.call::<mlua::Value>(n).unwrap());
                    started.elapsed()
                })
                .collect(),
        );
        t.as_secs_f64() * 1e9 / n as f64
    };
    println!("ns per step, median of {runs} runs:\n");
    println!("| what | n = 10,000 | n = 1,000,000 |");
    println!("|---|---|---|");
    println!(
        "| self tail recursion (Fennel, as compiled) | {:.1} | stack overflow |",
        per_step(&self_rec, 10_000)
    );
    println!(
        "| self tail call as a loop | {:.1} | {:.1} |",
        per_step(&self_loop, 10_000),
        per_step(&self_loop, 1_000_000)
    );
    println!(
        "| mutual tail recursion (Fennel, as compiled) | {:.1} | stack overflow |",
        per_step(&mutual, 10_000)
    );
    println!(
        "| mutual, trampoline of thunks (a closure per step) | {:.1} | {:.1} |",
        per_step(&thunks, 10_000),
        per_step(&thunks, 1_000_000)
    );
    println!(
        "| mutual, trampoline returning (function, argument) | {:.1} | {:.1} |",
        per_step(&steps, 10_000),
        per_step(&steps, 1_000_000)
    );

    println!("\n## Interrupt latency\n");
    let spin = Package::load("spin", &[], "function spin() while true do end end", &host).unwrap();
    let latencies: Vec<Duration> = (0..runs)
        .map(|_| {
            let r = spin.with_budget(Duration::from_millis(5), |s| s.call("spin", ()));
            assert!(r.value.is_err());
            r.interrupt_latency.unwrap()
        })
        .collect();
    let max = *latencies.iter().max().unwrap();
    println!(
        "Infinite loop, interrupt armed by a watchdog thread: median {:.1} µs, max {:.1} µs over {runs} runs.",
        median(latencies).as_secs_f64() * 1e6,
        max.as_secs_f64() * 1e6
    );
}
