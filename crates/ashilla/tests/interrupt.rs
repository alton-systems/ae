// SPDX-License-Identifier: MPL-2.0

//! Question 2: can a runaway package be stopped?
//!
//! Ported from `luau-spike/tests/interrupt.rs`. The VM checks the
//! interrupt flag and burns fuel at every instruction; neither can be
//! caught by `try`, so the ways Luau code caught a one-shot interrupt
//! (pcall, xpcall, coroutines, nested pcall) have nothing to catch here.

use std::time::Duration;

use ashilla::{Data, Effect, Error, Host, Package};

/// Code that catches errors and goes on, every way the language allows.
/// Each inner loop is short and the outer one bounded, so if the
/// interrupt didn't hold, the call would end with `survived`.
const CATCHING: &str = r#"
(define (busy) (let loop ((i 0)) (when (< i 20000) (loop (+ i 1)))))
(define (spin) (spin))
(define (with-try)
  (let loop ((n 0)) (if (< n 300) (begin (try (busy) (lambda (e) e)) (loop (+ n 1))) 'survived)))
(define (with-nested-try)
  (let loop ((n 0))
    (if (< n 300)
        (begin (try (try (busy) (lambda (e) (busy))) (lambda (e) e)) (loop (+ n 1)))
        'survived)))
(define (with-handler-that-loops) (try (spin) (lambda (e) (spin))))
(define (with-retry) (let retry ((n 0)) (if (< n 300) (try (spin) (lambda (e) (retry (+ n 1)))) 'survived)))
(define (with-raise-in-handler) (try (try (spin) (lambda (e) (raise e))) (lambda (e) 'survived)))
"#;

const RUNAWAY: &str = r#"
(define (spin) (spin))
(define (ping) 1)
(define (spin-calls) (ping) (spin-calls))
(define (deep n) (+ 1 (deep (+ n 1))))
(define (answer) 42)
"#;

fn package(source: &str) -> Package {
    Package::load("runaway", &[], source, &Host::new(std::env::temp_dir())).unwrap()
}

#[test]
fn an_infinite_loop_is_interrupted_and_the_engine_survives() {
    let mut p = package(RUNAWAY);
    for f in ["spin", "spin-calls"] {
        let r = p.with_budget(Duration::from_millis(20), |p| p.call(f, &[]));
        assert_eq!(r.value, Err(Error::Interrupted), "{f}");
        let latency = r.interrupt_latency.expect("the watchdog fired");
        assert!(latency < Duration::from_millis(50), "{f}: {latency:?}");
        assert_eq!(p.call("answer", &[]).unwrap(), Data::Int(42));
    }
}

#[test]
fn straight_line_code_is_charged_and_stopped_without_a_call() {
    // The VM checks fuel and the interrupt once per batch of
    // instructions, not only at calls, so a long function with no call
    // and no loop is charged for each instruction and still stopped.
    let body = vec!["1"; 100_000].join(" ");
    let mut p = package(&format!("{RUNAWAY} (define (long) {body})"));
    p.set_fuel(10_000);
    assert_eq!(p.call("long", &[]), Err(Error::OutOfFuel));
    p.set_fuel(1_000_000_000);
    assert_eq!(p.call("long", &[]).unwrap(), Data::Int(1));
}

#[test]
fn an_infinite_loop_runs_out_of_fuel_without_a_watchdog() {
    let mut p = package(RUNAWAY);
    p.set_fuel(1_000_000);
    assert_eq!(p.call("spin", &[]), Err(Error::OutOfFuel));
    assert_eq!(p.call("answer", &[]).unwrap(), Data::Int(42));
}

#[test]
fn deep_recursion_is_bounded_by_the_memory_budget() {
    // Luau stops it at its stack limit, Steel not at all. Here frames are
    // charged like any other memory.
    let mut p = package(RUNAWAY);
    let r = p.with_budget(Duration::from_secs(10), |p| p.call("deep", &[Data::Int(0)]));
    assert_eq!(r.value, Err(Error::OutOfMemory));
    assert!(r.interrupt_latency.is_none());
    assert_eq!(p.call("answer", &[]).unwrap(), Data::Int(42));
}

#[test]
fn a_call_within_budget_is_not_interrupted() {
    let mut p = package(RUNAWAY);
    let r = p.with_budget(Duration::from_secs(5), |p| p.call("answer", &[]));
    assert!(r.interrupt_latency.is_none());
    assert_eq!(r.value.unwrap(), Data::Int(42));
    assert_eq!(p.call("answer", &[]).unwrap(), Data::Int(42));
}

#[test]
fn interrupting_one_package_leaves_the_other_running() {
    let dir = std::env::temp_dir().join(format!("ashilla-int-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("note.txt"), "hello").unwrap();
    let host = Host::new(&dir);
    let mut a = Package::load("a", &[], RUNAWAY, &host).unwrap();
    let mut b = Package::load(
        "b",
        &[Effect::FsRead],
        r#"(define (note) (read-file (map-ref caps 'fs) "note.txt"))"#,
        &host,
    )
    .unwrap();
    let r = a.with_budget(Duration::from_millis(20), |a| a.call("spin", &[]));
    assert_eq!(r.value, Err(Error::Interrupted));
    assert_eq!(b.call("note", &[]).unwrap(), Data::str("hello"));
}

#[test]
fn a_long_builtin_is_charged_before_it_runs() {
    // In Steel and Luau, one long builtin held the interrupt until it
    // returned. Here a builtin burns fuel for its work before doing it,
    // and checks memory before allocating: too little of either and it
    // doesn't start.
    let mut p = package("(define (big n) (vector-length (make-vector n 0)))");
    p.set_fuel(1_000);
    assert_eq!(
        p.call("big", &[Data::Int(1_000_000)]),
        Err(Error::OutOfFuel)
    );
    p.set_fuel(1_000_000_000);
    assert_eq!(
        p.call("big", &[Data::Int(100_000_000)]),
        Err(Error::OutOfMemory)
    );
    // What does fit runs to the end without a check, but it is bounded
    // by the memory budget: well under the interrupt's budget here.
    let r = p.with_budget(Duration::from_secs(5), |p| {
        p.call("big", &[Data::Int(3_000_000)])
    });
    assert_eq!(r.value, Ok(Data::Int(3_000_000)));
    assert!(r.elapsed < Duration::from_secs(1), "{:?}", r.elapsed);
}

#[test]
fn a_runaway_that_catches_errors_is_still_stopped() {
    let mut p = package(CATCHING);
    // `try` does catch ordinary errors, so the test means something.
    assert_eq!(
        p.run("(try (car 1) (lambda (e) 'caught))").unwrap(),
        Data::Sym("caught".into())
    );
    for f in [
        "with-try",
        "with-nested-try",
        "with-handler-that-loops",
        "with-retry",
        "with-raise-in-handler",
    ] {
        let r = p.with_budget(Duration::from_millis(20), |p| p.call(f, &[]));
        assert_eq!(r.value, Err(Error::Interrupted), "{f}");
        assert!(
            r.elapsed < Duration::from_millis(500),
            "{f}: {:?}",
            r.elapsed
        );
    }
    assert_eq!(p.run("(+ 1 1)").unwrap(), Data::Int(2));
}

#[test]
fn running_out_of_fuel_or_memory_cannot_be_caught_either() {
    let mut p = package(CATCHING);
    p.set_fuel(1_000_000);
    assert_eq!(
        p.call("with-handler-that-loops", &[]),
        Err(Error::OutOfFuel)
    );
    p.set_fuel(1_000_000_000);
    let hoard = "(try (let loop ((l '())) (loop (cons l l))) (lambda (e) 'caught))";
    assert_eq!(p.run(hoard), Err(Error::OutOfMemory));
}

#[test]
fn the_interrupt_stays_on_until_the_host_clears_it() {
    let mut p = package(RUNAWAY);
    let interrupt = p.interrupt_handle();
    interrupt.arm();
    assert_eq!(p.call("answer", &[]), Err(Error::Interrupted));
    assert_eq!(p.run("(+ 1 1)"), Err(Error::Interrupted));
    assert_eq!(p.reload("(define (answer) 0)"), Err(Error::Interrupted));
    interrupt.disarm();
    assert_eq!(p.call("answer", &[]).unwrap(), Data::Int(42));
}

#[test]
fn one_watchdog_serves_call_after_call() {
    let mut p = package(RUNAWAY);
    // Calls in a row with a long budget, then one with a short budget:
    // the watchdog, asleep until a later deadline, wakes for it.
    for _ in 0..3 {
        let r = p.with_budget(Duration::from_secs(60), |p| p.call("answer", &[]));
        assert_eq!(r.value.unwrap(), Data::Int(42));
    }
    let r = p.with_budget(Duration::from_millis(20), |p| p.call("spin", &[]));
    assert_eq!(r.value, Err(Error::Interrupted));
    // A deadline a finished call left behind never fires on the next.
    let r = p.with_budget(Duration::from_millis(5), |p| p.call("answer", &[]));
    assert_eq!(r.value.unwrap(), Data::Int(42));
    std::thread::sleep(Duration::from_millis(30));
    let r = p.with_budget(Duration::from_secs(60), |p| p.call("answer", &[]));
    assert!(r.interrupt_latency.is_none());
    assert_eq!(r.value.unwrap(), Data::Int(42));
}
