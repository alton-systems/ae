// SPDX-License-Identifier: MPL-2.0

//! Tail calls: every call in tail position replaces its caller's frame,
//! self and mutual, through every form that has a tail position. Deep
//! recursion that isn't in tail position is bounded by the memory
//! budget, and fails as an error.

use ashilla::tail_calls::{MUTUAL, MUTUAL_THROUGH_FORMS, NAMED_LET, NOT_TAIL, SELF_TAIL};
use ashilla::{DEFAULT_LIMITS, Data, Error, Host, Limits, Package};

fn package(source: &str) -> Package {
    Package::load("tail", &[], source, &Host::new(std::env::temp_dir())).unwrap()
}

#[test]
fn self_tail_calls_run_at_any_depth_in_constant_memory() {
    let mut p = package(&format!("{SELF_TAIL}{NAMED_LET}"));
    // Ten million in release; a debug build is about 20 times slower.
    let deepest = if cfg!(debug_assertions) {
        1_000_000
    } else {
        10_000_000
    };
    for f in ["count", "count-loop"] {
        for n in [10_000, 1_000_000, deepest] {
            let args = if f == "count" {
                vec![Data::Int(n), Data::Int(0)]
            } else {
                vec![Data::Int(n)]
            };
            assert_eq!(p.call(f, &args).unwrap(), Data::Int(n), "{f} {n}");
        }
    }
    p.collect_garbage();
    assert!(p.memory_used() < 1 << 20, "{}", p.memory_used());
}

#[test]
fn mutual_tail_calls_need_no_trampoline() {
    let mut p = package(&format!("{MUTUAL}{MUTUAL_THROUGH_FORMS}"));
    assert_eq!(
        p.call("even?", &[Data::Int(1_000_000)]).unwrap(),
        Data::Bool(true)
    );
    assert_eq!(
        p.call("even?", &[Data::Int(1_000_001)]).unwrap(),
        Data::Bool(false)
    );
    assert_eq!(
        p.call("ping", &[Data::Int(1_000_000)]).unwrap(),
        Data::Sym("ping".into())
    );
    assert_eq!(
        p.call("ping", &[Data::Int(1_000_001)]).unwrap(),
        Data::Sym("pong".into())
    );
}

#[test]
fn a_tail_call_runs_in_a_bounded_memory_budget() {
    // With a 1 MiB budget, a million-deep self tail call still runs:
    // it never holds more than one frame.
    let host = Host::new(std::env::temp_dir());
    let small = Limits {
        memory: 1 << 20,
        ..DEFAULT_LIMITS
    };
    let mut p = Package::load_granted("small", &[], vec![], MUTUAL, &host, small).unwrap();
    assert_eq!(
        p.call("even?", &[Data::Int(1_000_000)]).unwrap(),
        Data::Bool(true)
    );
}

#[test]
fn deep_recursion_not_in_tail_position_runs_out_of_memory() {
    let host = Host::new(std::env::temp_dir());
    let small = Limits {
        memory: 4 << 20,
        ..DEFAULT_LIMITS
    };
    let mut p = Package::load_granted("deep", &[], vec![], NOT_TAIL, &host, small).unwrap();
    assert_eq!(
        p.call("deep", &[Data::Int(10_000)]).unwrap(),
        Data::Int(10_000)
    );
    assert_eq!(
        p.call("deep", &[Data::Int(1_000_000)]),
        Err(Error::OutOfMemory)
    );
    // The engine keeps working, and its memory comes back.
    assert_eq!(p.call("deep", &[Data::Int(100)]).unwrap(), Data::Int(100));
    p.collect_garbage();
    assert!(p.memory_used() < 1 << 20, "{}", p.memory_used());
}

#[test]
fn the_limit_on_deep_recursion_is_the_budget_not_a_fixed_depth() {
    // Luau stops at 19,997 frames whatever the memory. Here the depth
    // grows with the budget.
    let host = Host::new(std::env::temp_dir());
    let mut deepest = Vec::new();
    for (i, mib) in [4usize, 16].into_iter().enumerate() {
        let limits = Limits {
            memory: mib << 20,
            ..DEFAULT_LIMITS
        };
        let mut p =
            Package::load_granted(&format!("d{i}"), &[], vec![], NOT_TAIL, &host, limits).unwrap();
        let (mut lo, mut hi) = (1_000i64, 10_000_000i64);
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if p.call("deep", &[Data::Int(mid)]).is_ok() {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        println!("deepest non-tail recursion in {mib} MiB: {lo}");
        deepest.push(lo);
    }
    assert!(deepest[1] > 3 * deepest[0], "{deepest:?}");
}
