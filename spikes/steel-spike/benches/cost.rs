//! Question 3: what does Steel cost?
//!
//! A plain timed loop, not criterion: the numbers only need to say
//! "negligible", "noticeable" or "too much" next to ae's own startup.
//! Run with `cargo bench -p steel-spike --bench cost`; pass `--quick`
//! (CI does) for fewer repetitions.
//!
//! Memory is counted with `meter::CountingAlloc`: live heap bytes, not
//! RSS.

use std::hint::black_box;
use std::time::{Duration, Instant};

use steel::SteelVal;
use steel::rvals::{IntoSteelVal, SteelVector};
use steel::steel_vm::engine::Engine;
use steel::steel_vm::register_fn::RegisterFn;
use steel_spike::meter::{CountingAlloc, live_bytes};
use steel_spike::minimap::{STEEL_MINIMAP, minimap, sample_text};
use steel_spike::{Host, Package, light_engine};

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

fn median(mut xs: Vec<Duration>) -> Duration {
    xs.sort();
    xs[xs.len() / 2]
}

fn mib(bytes: isize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn rss_mib() -> f64 {
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1)?.parse::<f64>().ok())
        .map(|pages| pages * 4096.0 / (1024.0 * 1024.0))
        .unwrap_or(f64::NAN)
}

/// Time and live-heap growth of `make`, keeping what it returns alive.
fn startup<T>(label: &str, runs: usize, make: impl Fn() -> T) {
    let mut times = Vec::with_capacity(runs);
    let mut bytes = Vec::with_capacity(runs);
    for _ in 0..runs {
        let before = live_bytes();
        let started = Instant::now();
        let made = make();
        times.push(started.elapsed());
        bytes.push(live_bytes() - before);
        drop(black_box(made));
    }
    bytes.sort();
    println!(
        "| {label} | {:.2} ms | {:.2} ms | {:.1} MiB |",
        times[0].as_secs_f64() * 1e3,
        median(times).as_secs_f64() * 1e3,
        mib(bytes[bytes.len() / 2]),
    );
}

fn main() {
    let quick = std::env::args().any(|a| a == "--quick");
    let runs = if quick { 3 } else { 20 };
    let calls = if quick { 10_000 } else { 200_000 };

    println!("## Machine\n");
    println!(
        "{} cores, {}, {} build\n",
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(0),
        std::env::consts::ARCH,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );

    println!("## Startup\n");
    println!(
        "First run includes Steel's thread-local tables (builtin modules), built once per thread.\n"
    );
    println!("| what | first | median | live heap (median) |");
    println!("|---|---|---|---|");
    let rss_before = rss_mib();
    startup(
        "light engine (pure primitives + light prelude)",
        runs,
        light_engine,
    );
    startup("Engine::new() (Steel's full prelude)", runs, Engine::new);
    let host = Host::new(std::env::temp_dir());
    startup("ten light packages", runs, || {
        (0..10)
            .map(|i| Package::load(&format!("p{i}"), &[], "(define (f x) x)", &host).unwrap())
            .collect::<Vec<_>>()
    });
    println!(
        "\nRSS of this process after the startup runs: {:.1} MiB (was {:.1} MiB before)\n",
        rss_mib(),
        rss_before
    );

    println!("## Per call\n");
    // An empty package, then the host function, then the command
    // that calls it: Steel resolves globals when it compiles.
    let mut p = Package::load("echo", &[], "", &host).unwrap();
    p.engine.register_fn("host-echo", |x: isize| x + 1);
    p.run("(define (command x) (host-echo x))").unwrap();
    let by_name = {
        let started = Instant::now();
        for i in 0..calls {
            black_box(p.call("command", vec![SteelVal::IntV(i as isize)]).unwrap());
        }
        started.elapsed() / calls as u32
    };
    let function = p.engine.extract_value("command").unwrap();
    let by_value = {
        let started = Instant::now();
        for i in 0..calls {
            black_box(
                p.engine
                    .call_function_with_args(function.clone(), vec![SteelVal::IntV(i as isize)])
                    .unwrap(),
            );
        }
        started.elapsed() / calls as u32
    };
    println!("host → Steel `(command x)` → host `host-echo` → back, {calls} calls:\n");
    println!("| call | per call |");
    println!("|---|---|");
    println!(
        "| by name (`call_function_by_name_with_args`) | {:.2} µs |",
        by_name.as_secs_f64() * 1e6
    );
    println!(
        "| by value (`call_function_with_args`) | {:.2} µs |",
        by_value.as_secs_f64() * 1e6
    );

    println!("\n## Minimap of 10,000 lines\n");
    let lines = sample_text(10_000);
    let chars: usize = lines.iter().map(|l| l.len()).sum();
    let mut mm = Package::load("minimap", &[], STEEL_MINIMAP, &host).unwrap();
    let rust_time = median(
        (0..runs)
            .map(|_| {
                let started = Instant::now();
                black_box(minimap(black_box(&lines)));
                started.elapsed()
            })
            .collect(),
    );
    let mut convert = Vec::new();
    let mut steel_time = Vec::new();
    let mut steel_out = SteelVal::Void;
    for _ in 0..runs {
        let started = Instant::now();
        let arg = SteelVal::VectorV(
            lines
                .iter()
                .map(|l| SteelVal::StringV(l.as_str().into()))
                .collect::<SteelVector>(),
        );
        convert.push(started.elapsed());
        let started = Instant::now();
        steel_out = mm.call("minimap", vec![arg]).unwrap();
        steel_time.push(started.elapsed());
    }
    // The same program on Steel's full engine, where the compiler
    // knows the primitives (it emits opcodes for `+`, `car`, ...
    // instead of global calls). Not a candidate for packages (see
    // tests/attacks.rs); here only to measure what the light engine's
    // plain globals cost.
    let mut full = Engine::new();
    full.run(STEEL_MINIMAP).unwrap();
    let full_fn = full.extract_value("minimap").unwrap();
    let mut full_time = Vec::new();
    for _ in 0..runs {
        let arg = SteelVal::VectorV(
            lines
                .iter()
                .map(|l| SteelVal::StringV(l.as_str().into()))
                .collect::<SteelVector>(),
        );
        let started = Instant::now();
        let out = full
            .call_function_with_args(full_fn.clone(), vec![arg])
            .unwrap();
        full_time.push(started.elapsed());
        black_box(out);
    }
    let expected = minimap(&lines).into_steelval().unwrap();
    assert_eq!(steel_out, expected, "Steel and Rust minimaps differ");
    let rust_time_ms = rust_time.as_secs_f64() * 1e3;
    let steel_ms = median(steel_time).as_secs_f64() * 1e3;
    println!(
        "{} lines, {chars} characters, {} output rows; outputs identical.\n",
        lines.len(),
        lines.len().div_ceil(4)
    );
    println!("| implementation | median |");
    println!("|---|---|");
    println!("| Rust | {rust_time_ms:.3} ms |");
    println!("| Steel (call only) | {steel_ms:.3} ms |");
    println!(
        "| Steel, full engine (for comparison only) | {:.3} ms |",
        median(full_time).as_secs_f64() * 1e3
    );
    println!(
        "| Steel: building the argument vector | {:.3} ms |",
        median(convert).as_secs_f64() * 1e3
    );
    println!("\nSteel / Rust: {:.0}x", steel_ms / rust_time_ms);

    println!("\n## Interrupt latency\n");
    let mut spin =
        Package::load("spin", &[], "(define (spin) (let loop () (loop)))", &host).unwrap();
    let latencies: Vec<Duration> = (0..runs)
        .map(|_| {
            let r = spin.with_budget(Duration::from_millis(5), |s| s.call("spin", vec![]));
            assert!(r.value.is_err());
            r.interrupt_latency.unwrap()
        })
        .collect();
    let max = *latencies.iter().max().unwrap();
    println!(
        "Infinite loop, flag raised by a watchdog thread: median {:.1} µs, max {:.1} µs over {runs} runs.",
        median(latencies).as_secs_f64() * 1e6,
        max.as_secs_f64() * 1e6
    );
}
