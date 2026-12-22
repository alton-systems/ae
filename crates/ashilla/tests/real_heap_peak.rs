// SPDX-License-Identifier: MPL-2.0

//! The budget against the real heap at its peak, while a call runs.
//! `real_heap.rs` measures what a package keeps; this one measures the
//! working memory a call uses on the way, which is gone by the time it
//! returns: the value stack, the compiler's, and builtins' temporaries.
//!
//! Each row runs one call in a package with a 4 MiB budget and records
//! the most the allocator held during it. The call may finish or run
//! out of memory; either way the peak must stay within the tolerance.
//!
//! **Tolerance:** at most twice the budget, plus 1 MiB for the engine
//! and the measurement. Before the accounting covered working memory,
//! the first two rows peaked at 1,247 MiB and 128 MiB.
//!
//! The counting allocator is measuring equipment in this test crate,
//! as in `real_heap.rs`; the VM crate is `#![forbid(unsafe_code)]`.
//! There is one test in this file, so no other test thread allocates
//! while it counts.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

use ashilla::{DEFAULT_LIMITS, Host, Limits, Package};

static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

fn grew(by: isize) {
    let now = LIVE.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

struct PeakAlloc;

unsafe impl GlobalAlloc for PeakAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grew(layout.size() as isize);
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
            grew(new_size as isize - layout.size() as isize);
        }
        new
    }
}

#[global_allocator]
static ALLOC: PeakAlloc = PeakAlloc;

const BUDGET: usize = 4 << 20;
const FACTOR: isize = 2;
const SLACK: isize = 1 << 20;

#[test]
fn working_memory_stays_within_twice_the_budget() {
    let host = Host::new(std::env::temp_dir());
    let zeros = vec!["0"; 2000].join(" ");
    let wide = format!("(define (wide n) (if (= n 0) 0 (vector {zeros} (wide (- n 1)))))");
    let mut doubled = "1".to_string();
    for _ in 0..22 {
        doubled = format!("(dbl {doubled})");
    }
    let doubling =
        format!("(define-syntax dbl (syntax-rules () ((_ e) (e e)))) (define (f) {doubled})");
    let big_list =
        "(define l (let loop ((i 0) (acc '())) (if (= i 20000) acc (loop (+ i 1) (cons i acc)))))";
    let long_source = format!(
        "(define src \"(list {})\")",
        (0..60_000)
            .map(|i| (i % 10).to_string())
            .collect::<Vec<_>>()
            .join(" ")
    );
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "values held on the stack by a deep recursion (2,000 per level)",
            wide,
            "(wide 12000)",
        ),
        (
            "code a macro doubles 22 times, compiled (the template adds no symbol)",
            String::new(),
            &doubling,
        ),
        ("reverse", big_list.into(), "(reverse l)"),
        ("apply", big_list.into(), "(apply + l)"),
        ("list->vector", big_list.into(), "(list->vector l)"),
        (
            "equal? on two long lists",
            big_list.into(),
            "(equal? l (reverse (reverse l)))",
        ),
        ("repr", big_list.into(), "(repr l)"),
        (
            "error with many arguments",
            big_list.into(),
            "(apply error \"many\" l)",
        ),
        (
            "string-append of many copies",
            "(define s (make-string-of 1000))".into(),
            "(apply string-append (let loop ((i 0) (acc '())) (if (= i 3000) acc (loop (+ i 1) (cons s acc)))))",
        ),
        (
            "map-keys of a large map",
            "(define m (make-map)) (let loop ((i 0)) (when (< i 20000) (map-set! m (number->string i) i) (loop (+ i 1))))".into(),
            "(map-keys m)",
        ),
        (
            "eval-in of a long source",
            long_source,
            "(eval-in '() src)",
        ),
    ];
    let mut report = String::new();
    let mut over = Vec::new();
    for (label, setup, call) in rows {
        let mut p = Package::load_granted(
            "peak",
            &[],
            vec![],
            "(define (make-string-of n) (let loop ((s \"x\")) (if (>= (string-length s) n) s (loop (string-append s s)))))",
            &host,
            Limits {
                memory: BUDGET,
                ..DEFAULT_LIMITS
            },
        )
        .unwrap();
        if !setup.is_empty() {
            p.run(&setup)
                .unwrap_or_else(|e| panic!("{label}: setup: {e}"));
        }
        let before = LIVE.load(Ordering::Relaxed);
        PEAK.store(before, Ordering::Relaxed);
        let outcome = p.run(call);
        let peak = PEAK.load(Ordering::Relaxed) - before;
        assert!(
            p.memory_used() <= BUDGET,
            "{label}: charged {}",
            p.memory_used()
        );
        report.push_str(&format!(
            "{label}: peak {:.1} MiB, {}\n",
            peak as f64 / (1 << 20) as f64,
            match &outcome {
                Ok(_) => "finished".to_string(),
                Err(e) => e.to_string().chars().take(40).collect(),
            }
        ));
        if peak > FACTOR * BUDGET as isize + SLACK {
            over.push(label);
        }
    }
    eprint!("{report}");
    assert!(over.is_empty(), "past the tolerance: {over:?}\n{report}");
}
