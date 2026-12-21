//! Tail calls: Luau has none. What happens to deep tail recursion
//! written in Fennel, and what a compiler would have to emit instead.

use luau_spike::fennel::compile;
use luau_spike::tail_calls::{
    FENNEL_MUTUAL, FENNEL_SELF, FENNEL_SELF_TAIL_BANG, LUAU_MUTUAL_STEPS, LUAU_MUTUAL_THUNKS,
    LUAU_SELF, LUAU_SELF_AS_LOOP,
};
use luau_spike::{Host, Package};
use mlua::{Function, Value};

/// Loads a chunk that returns a function of `n` into a fresh package.
fn function(luau: &str) -> (Package, Function) {
    let p = Package::load("tail", &[], "", &Host::new(std::env::temp_dir())).unwrap();
    let f = p.run(luau).unwrap().as_function().unwrap().clone();
    (p, f)
}

fn overflows(f: &Function, n: i64) -> bool {
    matches!(f.call::<Value>(n), Err(e) if e.to_string().contains("stack overflow"))
}

#[test]
fn luau_has_no_proper_tail_calls() {
    let (_p, f) = function(LUAU_SELF);
    assert_eq!(f.call::<i64>(10_000).unwrap(), 10_000);
    assert!(overflows(&f, 100_000));
    // The deepest call that works: Luau's call depth limit, not a
    // memory limit.
    let (mut lo, mut hi) = (10_000, 100_000);
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if overflows(&f, mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    println!("deepest tail recursion: {lo}");
    assert!((15_000..25_000).contains(&lo), "{lo}");
}

#[test]
fn fennel_tail_recursion_overflows_like_plain_luau() {
    let compiled = compile(FENNEL_SELF).unwrap();
    // `tail!` checks the call is in tail position, and compiles to the
    // same Luau.
    assert_eq!(compile(FENNEL_SELF_TAIL_BANG).unwrap(), compiled);
    let (_p, f) = function(&compiled);
    assert_eq!(f.call::<i64>(10_000).unwrap(), 10_000);
    assert!(overflows(&f, 100_000));
    assert!(overflows(&f, 1_000_000));
}

#[test]
fn a_self_tail_call_as_a_loop_runs_at_any_depth() {
    let (_p, f) = function(LUAU_SELF_AS_LOOP);
    for n in [10_000, 1_000_000, 10_000_000] {
        assert_eq!(f.call::<i64>(n).unwrap(), n);
    }
}

#[test]
fn mutual_tail_calls_need_a_trampoline() {
    let (_p, direct) = function(&compile(FENNEL_MUTUAL).unwrap());
    assert!(direct.call::<bool>(10_000).unwrap());
    assert!(overflows(&direct, 100_000));
    for source in [LUAU_MUTUAL_THUNKS, LUAU_MUTUAL_STEPS] {
        let (_p, f) = function(source);
        assert!(f.call::<bool>(10_000).unwrap());
        assert!(!f.call::<bool>(1_000_001).unwrap());
        assert!(f.call::<bool>(1_000_000).unwrap());
    }
}

#[test]
fn the_overflow_is_an_error_and_the_vm_survives() {
    let (p, f) = function(&compile(FENNEL_SELF).unwrap());
    assert!(overflows(&f, 1_000_000));
    assert_eq!(p.run("return 1 + 1").unwrap(), Value::Integer(2));
    assert_eq!(f.call::<i64>(100).unwrap(), 100);
}
