//! Question 2, memory: Steel has no heap budget, so the host counts.
//!
//! This test binary installs `meter::CountingAlloc`, the way ae's
//! `main` would. The count is process-wide, and a test thread that
//! ends frees its thread-locals (Steel keeps its module tables there)
//! while the next test runs, so everything metered runs inside one
//! test, on one thread.

use std::time::Duration;

use steel::SteelVal;
use steel_spike::meter::{CountingAlloc, MemoryWatchdog, live_bytes};
use steel_spike::{Host, Package};

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

const LIMIT: usize = 64 << 20;

const HOGS: &str = r#"
(define (deep n) (+ 1 (deep (+ n 1))))
(define (hoard) (let loop ([v '()]) (loop (cons (make-string 100 #\a) v))))
(define (answer) 42)
"#;

fn package() -> Package {
    Package::load("hog", &[], HOGS, &Host::new(std::env::temp_dir())).unwrap()
}

fn run_with_memory_budget(
    p: &mut Package,
    f: &str,
    args: Vec<SteelVal>,
) -> (Result<SteelVal, String>, isize) {
    let dog = MemoryWatchdog::arm(p.controller(), LIMIT, Duration::from_millis(1));
    let result = p.call(f, args);
    let report = dog.disarm();
    p.controller().resume();
    assert!(
        report.fired_at.is_some(),
        "{f}: the budget was never crossed"
    );
    (result, report.peak_growth)
}

#[test]
fn a_memory_budget_stops_runaways() {
    the_counting_allocator_is_installed();
    deep_recursion_is_stopped_by_a_memory_budget();
    unbounded_allocation_is_stopped_by_a_memory_budget();
}

fn the_counting_allocator_is_installed() {
    let before = live_bytes();
    let v = std::hint::black_box(vec![1u8; 64 << 20]);
    let after = live_bytes();
    assert!(after - before >= 32 << 20, "{before} -> {after}");
    drop(v);
}

fn deep_recursion_is_stopped_by_a_memory_budget() {
    let mut p = package();
    let (result, peak) = run_with_memory_budget(&mut p, "deep", vec![SteelVal::IntV(0)]);
    assert!(
        matches!(&result, Err(e) if e.contains("Interrupted")),
        "{result:?}"
    );
    // Polling every millisecond lets it overshoot a little.
    assert!(peak < (LIMIT as isize) * 4, "peak growth {peak}");
    eprintln!(
        "deep recursion: peak growth {} MiB over a {} MiB budget",
        peak >> 20,
        LIMIT >> 20
    );
    assert_eq!(format!("{:?}", p.call("answer", vec![]).unwrap()), "42");
}

fn unbounded_allocation_is_stopped_by_a_memory_budget() {
    let mut p = package();
    let (result, peak) = run_with_memory_budget(&mut p, "hoard", vec![]);
    assert!(
        matches!(&result, Err(e) if e.contains("Interrupted")),
        "{result:?}"
    );
    assert!(peak < (LIMIT as isize) * 4, "peak growth {peak}");
    eprintln!(
        "unbounded allocation: peak growth {} MiB over a {} MiB budget",
        peak >> 20,
        LIMIT >> 20
    );
    assert_eq!(format!("{:?}", p.call("answer", vec![]).unwrap()), "42");
}

/// Run in a child process by the test below: one primitive asks for
/// more memory than the machine has.
#[test]
#[ignore = "aborts the process; run as a child by a_huge_single_allocation_aborts_the_host"]
fn child_huge_allocation() {
    if std::env::var_os("STEEL_SPIKE_CHILD").is_none() {
        return;
    }
    let mut p = package();
    // 2^40 slots of 16 bytes: 16 TiB in one request.
    let _ = p.run("(make-vector 1099511627776 0)");
    // Only reached if the allocation somehow succeeded.
    std::process::exit(0);
}

#[test]
fn a_huge_single_allocation_aborts_the_host() {
    // No watchdog helps here: the request fails inside the primitive,
    // and Rust's default on allocation failure is to abort the
    // process. In-process, the only defence is primitives that check
    // sizes before allocating (or a fallible allocation path), which
    // Steel's do not.
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "child_huge_allocation",
            "--ignored",
            "--nocapture",
        ])
        .env("STEEL_SPIKE_CHILD", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(!status.success(), "the host survived: {status:?}");
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(6), "expected SIGABRT: {status:?}");
    }
}
