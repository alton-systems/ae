//! Question 2: can a runaway package be interrupted?
//!
//! Steel's VM checks a flag (`ThreadStateController::interrupt`)
//! before every instruction and returns an "Interrupted" error when it
//! is set. `Package::with_budget` arms a watchdog thread that raises
//! it. These tests check it lands, how fast, and that the engine and
//! the other packages keep working afterwards. Memory is in
//! `tests/memory.rs`, which installs a counting allocator.

use std::time::Duration;

use steel::SteelVal;
use steel_spike::{Effect, Host, Package};

const RUNAWAY: &str = r#"
(define (spin) (let loop () (loop)))
(define (spin-mutual) (define (ping) (pong)) (define (pong) (ping)) (ping))
(define (deep n) (+ 1 (deep (+ n 1))))
(define (answer) 42)
"#;

fn package() -> (Host, Package) {
    let host = Host::new(std::env::temp_dir());
    let p = Package::load("runaway", &[], RUNAWAY, &host).unwrap();
    (host, p)
}

fn interrupted(result: &Result<SteelVal, String>) -> bool {
    matches!(result, Err(e) if e.contains("Interrupted"))
}

#[test]
fn an_infinite_loop_is_interrupted_and_the_engine_survives() {
    let (_host, mut p) = package();
    for f in ["spin", "spin-mutual"] {
        let r = p.with_budget(Duration::from_millis(20), |p| p.call(f, vec![]));
        assert!(interrupted(&r.value), "{f}: {:?}", r.value);
        let latency = r.interrupt_latency.expect("the watchdog fired");
        // Measured at tens of microseconds; the bound only catches a
        // VM that stopped checking the flag.
        assert!(latency < Duration::from_millis(50), "{f}: {latency:?}");
        // The same engine runs again, with its definitions intact.
        let again = p.call("answer", vec![]).unwrap();
        assert_eq!(format!("{again:?}"), "42");
    }
}

#[test]
fn deep_recursion_is_interrupted_by_time() {
    // Steel has no recursion limit: the VM stack lives on the heap and
    // grows until memory runs out. Time stops it; memory is the real
    // budget (tests/memory.rs).
    let (_host, mut p) = package();
    let r = p.with_budget(Duration::from_millis(20), |p| {
        p.call("deep", vec![SteelVal::IntV(0)])
    });
    assert!(interrupted(&r.value), "{:?}", r.value);
    assert_eq!(format!("{:?}", p.call("answer", vec![]).unwrap()), "42");
}

#[test]
fn a_call_within_budget_is_not_interrupted() {
    let (_host, mut p) = package();
    let r = p.with_budget(Duration::from_secs(5), |p| p.call("answer", vec![]));
    assert!(r.interrupt_latency.is_none());
    assert_eq!(format!("{:?}", r.value.unwrap()), "42");
}

#[test]
fn interrupting_one_package_leaves_the_other_running() {
    let dir = std::env::temp_dir().join(format!("steel-spike-int-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("note.txt"), "hello").unwrap();
    let host = Host::new(&dir);
    let mut a = Package::load("a", &[], RUNAWAY, &host).unwrap();
    let mut b = Package::load(
        "b",
        &[Effect::FsRead],
        r#"(define (note) (fs-read "note.txt"))"#,
        &host,
    )
    .unwrap();
    let r = a.with_budget(Duration::from_millis(20), |a| a.call("spin", vec![]));
    assert!(interrupted(&r.value));
    // Each engine has its own flag: B was never paused.
    assert_eq!(
        format!("{:?}", b.call("note", vec![]).unwrap()),
        "\"hello\""
    );
}

#[test]
fn a_single_long_primitive_holds_the_interrupt_until_it_returns() {
    // The flag is checked between instructions. One primitive that
    // runs long (here: building a 200 MB string) runs to the end; the
    // interrupt lands after it. The latency is the primitive's run
    // time, not the VM's.
    let (_host, mut p) = package();
    p.run(r#"(define (big) (string-length (make-string 200000000 #\a)))"#)
        .unwrap();
    let r = p.with_budget(Duration::from_millis(1), |p| p.call("big", vec![]));
    let latency = r.interrupt_latency.expect("the watchdog fired");
    // The primitive ran to the end: the interrupt either landed after
    // it, or the call finished first.
    assert!(r.elapsed >= latency);
    assert_eq!(format!("{:?}", p.call("answer", vec![]).unwrap()), "42");
}
