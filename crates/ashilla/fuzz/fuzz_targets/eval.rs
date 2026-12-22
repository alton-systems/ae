// SPDX-License-Identifier: MPL-2.0

//! Any text read, compiled and run in a fresh package with small
//! budgets: it returns a value or an error, never panics, never reports
//! an internal error, never goes over its memory budget, and the engine
//! keeps working afterwards.
//!
//! A fresh package per input: one shared between inputs keeps its
//! `state` across reloads, by design, so an input that fills it leaves
//! every later input out of memory.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ashilla::{Data, Error, Host, Limits, Package};

const LIMITS: Limits = Limits {
    memory: 1 << 20,
    fuel: 100_000,
};

fuzz_target!(|data: &[u8]| {
    let Ok(source) = std::str::from_utf8(data) else {
        return;
    };
    let host = Host::new(std::env::temp_dir());
    let mut p = Package::load_granted("fuzz", &[], vec![], "", &host, LIMITS).unwrap();
    let result = p.run(source);
    assert!(!matches!(result, Err(Error::Internal(_))), "{result:?}");
    assert!(p.memory_used() <= LIMITS.memory);
    p.set_fuel(LIMITS.fuel);
    // A second chunk in the same package after the first one, whatever
    // it did (it may have redefined `+` in its module), then a reload,
    // which starts the module over.
    let after = p.run("(+ 1 1)");
    assert!(!matches!(after, Err(Error::Internal(_))), "{after:?}");
    assert!(p.memory_used() <= LIMITS.memory);
    if let Err(e) = p.reload("(define (two) (+ 1 1))") {
        assert_eq!(e, Error::OutOfMemory, "reload failed");
        return;
    }
    assert_eq!(p.call("two", &[]), Ok(Data::Int(2)));
});
