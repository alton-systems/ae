// SPDX-License-Identifier: MPL-2.0

//! Question 3 on our own Lisp: what does it cost? The same sections as
//! `spikes/luau-spike/benches/cost.rs`.
//!
//! Run with `cargo bench -p ashilla --bench cost`; `--quick` (CI)
//! does fewer repetitions. Memory is live heap, counted by a wrapping
//! global allocator, as in the other spikes. The allocator is the one
//! `unsafe` here: it is measuring equipment in the bench, a separate
//! crate; the VM crate itself is `#![forbid(unsafe_code)]`. The
//! engine's own accounting (what it charges to the budget) is printed
//! next to it.

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use ashilla::minimap::{LISP_MINIMAP, minimap, sample_text};
use ashilla::tail_calls::{MUTUAL, NAMED_LET, SELF_TAIL};
use ashilla::{Data, Effect, Host, Package, repl};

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

fn mib(bytes: isize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn startup(label: &str, runs: usize, make: impl Fn() -> Vec<Package>) {
    let mut times = Vec::with_capacity(runs);
    let mut bytes = Vec::with_capacity(runs);
    let mut charged = 0;
    for _ in 0..runs {
        let before = LIVE.load(Ordering::Relaxed);
        let started = Instant::now();
        let made = make();
        times.push(started.elapsed());
        bytes.push(LIVE.load(Ordering::Relaxed) - before);
        charged = made.iter().map(|p| p.memory_used()).sum::<usize>();
        drop(black_box(made));
    }
    bytes.sort();
    println!(
        "| {label} | {:.3} ms | {:.3} ms | {:.2} MiB | {:.2} MiB |",
        ms(times[0]),
        ms(median(times)),
        mib(bytes[bytes.len() / 2]),
        mib(charged as isize),
    );
}

fn main() {
    let quick = std::env::args().any(|a| a == "--quick");
    let runs = if quick { 3 } else { 20 };
    let calls = if quick { 10_000 } else { 200_000 };
    let host = Host::new(std::env::temp_dir());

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
        },
    );

    println!("## Startup\n");
    println!("| what | first | median | live heap (median) | charged to the budgets |");
    println!("|---|---|---|---|---|");
    startup("one package (base library, prelude compiled)", runs, || {
        vec![Package::load("p", &[], "", &host).unwrap()]
    });
    startup("ten packages", runs, || {
        (0..10)
            .map(|i| Package::load(&format!("p{i}"), &[], "(define (f x) x)", &host).unwrap())
            .collect()
    });

    println!("\n## The budget against the real heap\n");
    let numbers: Vec<String> = (0..4000).map(|i| (i * 7919).to_string()).collect();
    let kept_compiles = format!(
        "(let loop ((i 0) (l '())) (map-set! state 'l l) (loop (+ i 1) (cons (eval-in '() \"(lambda () (vector {}))\") l)))",
        numbers.join(" ")
    );
    println!("| package filled to a 16 MiB budget with | charged | live heap |");
    println!("|---|---|---|");
    for (label, fill) in [
        (
            "pairs",
            "(let loop ((l '())) (map-set! state 'l l) (loop (cons 1 l)))",
        ),
        (
            "8-slot vectors",
            "(let loop ((l '())) (map-set! state 'l l) (loop (cons (make-vector 8 0) l)))",
        ),
        (
            "short strings",
            "(let loop ((l '())) (map-set! state 'l l) (loop (cons (string-append \"ab\" \"cd\") l)))",
        ),
        (
            "map entries",
            "(let ((m (make-map))) (map-set! state 'm m) (let loop ((i 0)) (map-set! m i i) (loop (+ i 1))))",
        ),
        (
            "closures",
            "(let loop ((l '())) (map-set! state 'l l) (loop (cons (lambda () l) l)))",
        ),
        (
            "symbols with 64 KiB names",
            "(let grow ((s \"x\") (n 0)) (if (< n 16) (grow (string-append s s) (+ n 1)) \
             (let loop ((i 0)) (string->symbol (string-append s (number->string i))) (loop (+ i 1)))))",
        ),
        ("procedures from separate compiles", &kept_compiles),
    ] {
        let before = LIVE.load(Ordering::Relaxed);
        let mut p = Package::load_granted(
            "full",
            &[],
            vec![],
            "",
            &host,
            ashilla::Limits {
                memory: 16 << 20,
                ..ashilla::DEFAULT_LIMITS
            },
        )
        .unwrap();
        assert!(p.run(fill).is_err());
        p.collect_garbage();
        let live = LIVE.load(Ordering::Relaxed) - before;
        println!(
            "| {label} | {:.1} MiB | {:.1} MiB |",
            mib(p.memory_used() as isize),
            mib(live)
        );
    }

    println!("\n## Per call\n");
    // There are no host functions in the language: the only way out is
    // a capability. `command` calls a builtin instead.
    let mut p = Package::load("echo", &[], "(define (command x) (+ x 1))", &host).unwrap();
    let by_name = {
        let started = Instant::now();
        for i in 0..calls {
            black_box(p.call("command", &[Data::Int(i as i64)]).unwrap());
        }
        started.elapsed() / calls as u32
    };
    let f = p.function("command").unwrap();
    let by_value = {
        let started = Instant::now();
        for i in 0..calls {
            black_box(p.call_value(&f, &[Data::Int(i as i64)]).unwrap());
        }
        started.elapsed() / calls as u32
    };
    println!("host → Lisp `(command x)` → builtin `+` → back, {calls} calls:\n");
    println!("| call | per call |");
    println!("|---|---|");
    println!(
        "| by name (`Package::call`) | {:.2} µs |",
        by_name.as_secs_f64() * 1e6
    );
    println!(
        "| by value (`Package::call_value` on a pinned procedure) | {:.2} µs |",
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
    let mut mm = Package::load(
        "mm",
        &[],
        &format!("{LISP_MINIMAP} (define (size v) (vector-length v))"),
        &host,
    )
    .unwrap();
    let arg = || Data::Vector(lines.iter().map(|l| Data::str(l)).collect());
    let mut out = Data::Nil;
    let lisp = median(
        (0..runs)
            .map(|_| {
                let a = arg();
                let started = Instant::now();
                out = mm.call("minimap", &[a]).unwrap();
                started.elapsed()
            })
            .collect(),
    );
    let Data::List(rows) = out else {
        panic!("not a list")
    };
    let rows: Vec<String> = rows
        .into_iter()
        .map(|r| r.as_str().unwrap().to_string())
        .collect();
    assert_eq!(rows, expected, "Lisp and Rust minimaps differ");
    let convert = median(
        (0..runs)
            .map(|_| {
                let a = arg();
                let started = Instant::now();
                black_box(mm.call("size", &[a]).unwrap());
                started.elapsed()
            })
            .collect(),
    );
    println!(
        "{} lines, {chars} characters, {} output rows; outputs identical.\n",
        lines.len(),
        lines.len().div_ceil(4)
    );
    println!("| implementation | median |");
    println!("|---|---|");
    println!("| Rust | {:.3} ms |", ms(rust));
    println!(
        "| Lisp, argument and result conversion included | {:.3} ms |",
        ms(lisp)
    );
    println!(
        "| Lisp: building the argument vector (a call of `vector-length`) | {:.3} ms |",
        ms(convert)
    );
    println!("\nLisp / Rust: {:.0}x", ms(lisp) / ms(rust));

    println!("\n## Capability call\n");
    let dir = std::env::temp_dir().join(format!("ashilla-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("note.txt"), "a note").unwrap();
    let mut reader = Package::load(
        "reader",
        &[Effect::FsRead],
        r#"(define (note) (read-file (map-ref caps 'fs) "note.txt"))"#,
        &Host::new(&dir),
    )
    .unwrap();
    let read_calls = calls / 10;
    let started = Instant::now();
    for _ in 0..read_calls {
        black_box(reader.call("note", &[]).unwrap());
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
        "| `read-file` of a 6-byte file from Lisp (host record, path check, log, read) | {:.2} µs |",
        per_read.as_secs_f64() * 1e6
    );
    println!(
        "| the same read from Rust, no check | {:.2} µs |",
        per_rust_read.as_secs_f64() * 1e6
    );

    println!("\n## REPL\n");
    let mut target = Package::load("target", &[], "", &host).unwrap();
    let mut line_times = |line: &str| {
        median(
            (0..runs)
                .map(|_| {
                    let started = Instant::now();
                    black_box(repl::eval(line, &mut target).unwrap());
                    started.elapsed()
                })
                .collect(),
        )
    };
    let simple = line_times("(+ 1 2)");
    let define = line_times(r#"(define (greet n) (string-append "hi " n))"#);
    let with_macro = line_times(
        "(define-syntax twice (syntax-rules () ((_ e) (begin e e)))) \
         (twice (map-set! state 'n (+ 1 (map-ref state 'n 0)))) (map-ref state 'n)",
    );
    println!("| what | median |");
    println!("|---|---|");
    println!("| starting the compiler | none: it is the package's own |");
    println!(
        "| `(+ 1 2)`: read, compile, run, watchdog thread | {:.3} ms |",
        ms(simple)
    );
    println!("| defining a function | {:.3} ms |", ms(define));
    println!("| a line with a macro | {:.3} ms |", ms(with_macro));

    println!("\n## Tail calls\n");
    let mut tail = Package::load(
        "tail",
        &[],
        &format!("{SELF_TAIL}{NAMED_LET}{MUTUAL}"),
        &host,
    )
    .unwrap();
    let mut per_step = |call: &str, n: i64| {
        let args: Vec<Data> = match call {
            "count" => vec![Data::Int(n), Data::Int(0)],
            _ => vec![Data::Int(n)],
        };
        let t = median(
            (0..runs)
                .map(|_| {
                    let started = Instant::now();
                    black_box(tail.call(call, &args).unwrap());
                    started.elapsed()
                })
                .collect(),
        );
        t.as_secs_f64() * 1e9 / n as f64
    };
    println!("ns per step, median of {runs} runs:\n");
    println!("| what | n = 10,000 | n = 1,000,000 |");
    println!("|---|---|---|");
    for (label, f) in [
        ("self tail recursion", "count"),
        ("named let", "count-loop"),
        ("mutual tail recursion", "even?"),
    ] {
        println!(
            "| {label} | {:.1} | {:.1} |",
            per_step(f, 10_000),
            per_step(f, 1_000_000)
        );
    }

    println!("\n## Where the time goes\n");
    let mut parts = Package::load(
        "parts",
        &[],
        r#"
        (define (base n) (let loop ((i 0)) (when (< i n) (loop (+ i 1)))))
        (define (adds n) (let loop ((i 0)) (when (< i n) (+ i 1) (+ i 1) (+ i 1) (+ i 1) (loop (+ i 1)))))
        (define (lengths n) (let ((v (vector 1 2)))
          (let loop ((i 0)) (when (< i n) (vector-length v) (vector-length v) (vector-length v) (vector-length v) (loop (+ i 1))))))
        (define (consts n) (let loop ((i 0)) (when (< i n) 1 1 1 1 1 1 1 1 (loop (+ i 1)))))
        (define (id x) x)
        (define (calls n) (let loop ((i 0)) (when (< i n) (id i) (id i) (id i) (id i) (loop (+ i 1)))))
        "#,
        &host,
    )
    .unwrap();
    let n = if quick { 100_000 } else { 2_000_000 };
    let mut per_step = |f: &str| {
        median(
            (0..runs.min(5))
                .map(|_| {
                    let started = Instant::now();
                    black_box(parts.call(f, &[Data::Int(n)]).unwrap());
                    started.elapsed()
                })
                .collect(),
        )
        .as_secs_f64()
            * 1e9
            / n as f64
    };
    let base = per_step("base");
    let each = |f: &str, k: f64, per_step: &mut dyn FnMut(&str) -> f64| (per_step(f) - base) / k;
    println!("ns, from loops that differ only in the operation, n = {n}:\n");
    println!("| what | ns |");
    println!("|---|---|");
    println!(
        "| one step of a named-let loop (a closure call, a comparison, an addition) | {base:.1} |"
    );
    println!(
        "| an instruction (a constant, then a pop: half of it) | {:.1} |",
        each("consts", 16.0, &mut per_step)
    );
    println!(
        "| `(+ i 1)`, inline, and a pop | {:.1} |",
        each("adds", 4.0, &mut per_step)
    );
    println!(
        "| `(vector-length v)`, a builtin call, and a pop | {:.1} |",
        each("lengths", 4.0, &mut per_step)
    );
    println!(
        "| `(id i)`, a closure call (its window on the stack), and a pop | {:.1} |",
        each("calls", 4.0, &mut per_step)
    );

    println!("\n## Interrupt latency\n");
    let mut spin = Package::load("spin", &[], "(define (spin) (spin))", &host).unwrap();
    let latencies: Vec<Duration> = (0..runs)
        .map(|_| {
            let r = spin.with_budget(Duration::from_millis(5), |s| s.call("spin", &[]));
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
    // The figure above includes waking and joining the watchdog's
    // thread. This one is the VM alone: from the moment another thread
    // arms the flag to the moment the call has returned.
    let mut vm_only: Vec<Duration> = (0..runs.max(50))
        .map(|_| {
            let interrupt = spin.interrupt_handle();
            let (tx, rx) = std::sync::mpsc::channel();
            let arm = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(2));
                let at = Instant::now();
                interrupt.arm();
                tx.send(at).unwrap();
            });
            assert!(spin.call("spin", &[]).is_err());
            let done = Instant::now();
            let at = rx.recv().unwrap();
            arm.join().unwrap();
            spin.interrupt_handle().disarm();
            done - at
        })
        .collect();
    vm_only.sort();
    println!(
        "The VM alone, flag armed to call returned: median {:.2} µs, 90th percentile {:.2} µs over {} runs.",
        vm_only[vm_only.len() / 2].as_secs_f64() * 1e6,
        vm_only[vm_only.len() * 9 / 10].as_secs_f64() * 1e6,
        vm_only.len()
    );
}
