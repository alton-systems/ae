// SPDX-License-Identifier: MPL-2.0

//! The budget against the real heap. The other memory tests compare the
//! budget with itself; this one counts what the allocator really holds.
//! Both holes PR #89 found in the accounting were invisible to every
//! test until the bench measured this, so it runs in CI as a test.
//!
//! Each row fills a package's 4 MiB budget one way, collects, and
//! compares the live heap the package keeps with what it is charged.
//!
//! **Tolerance:** the live heap may be at most twice what is charged,
//! plus 256 KiB of fixed overhead for the engine and the measurement.
//! The bench measured 1.0 to 1.6 times; the two holes were about 900
//! and 1,000 times. A row that goes past it means something lives
//! outside the accounting.
//!
//! The counting allocator is the one `unsafe` here: it is measuring
//! equipment in this test crate, wrapping the system allocator. The VM
//! crate itself is `#![forbid(unsafe_code)]`. There is one test in this
//! file, so no other test thread allocates while it counts.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

use ashilla::{DEFAULT_LIMITS, Host, Limits, Package};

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

const BUDGET: usize = 4 << 20;
const FACTOR: isize = 2;
const SLACK: isize = 256 << 10;

#[test]
fn the_live_heap_stays_within_twice_what_is_charged() {
    let host = Host::new(std::env::temp_dir());
    let numbers: Vec<String> = (0..1000).map(|i| (i * 7919).to_string()).collect();
    let kept_compiles = format!(
        "(let loop ((i 0) (l '())) (map-set! state 'l l) \
         (loop (+ i 1) (cons (eval-in '() \"(lambda () (vector {}))\") l)))",
        numbers.join(" ")
    );
    let rows: [(&str, &str); 7] = [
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
            "symbols with 64 KiB names (PR #89's first hole)",
            "(let grow ((s \"x\") (n 0)) (if (< n 16) (grow (string-append s s) (+ n 1)) \
             (let loop ((i 0)) (string->symbol (string-append s (number->string i))) (loop (+ i 1)))))",
        ),
        (
            "procedures from separate compiles (PR #89's second hole)",
            &kept_compiles,
        ),
    ];
    let mut report = String::new();
    let mut over = Vec::new();
    for (label, fill) in rows {
        let before = LIVE.load(Ordering::Relaxed);
        let mut p = Package::load_granted(
            "full",
            &[],
            vec![],
            "",
            &host,
            Limits {
                memory: BUDGET,
                ..DEFAULT_LIMITS
            },
        )
        .unwrap();
        let outcome = p.run(fill);
        assert!(
            matches!(outcome, Err(ashilla::Error::OutOfMemory)),
            "{label}: {outcome:?}"
        );
        p.collect_garbage();
        let live = LIVE.load(Ordering::Relaxed) - before;
        let charged = p.memory_used() as isize;
        assert!(charged as usize <= BUDGET, "{label}: charged {charged}");
        report.push_str(&format!(
            "{label}: charged {charged}, live {live} ({:.2}x)\n",
            live as f64 / charged as f64
        ));
        if live > FACTOR * charged + SLACK {
            over.push(label);
        }
        drop(p);
    }
    eprint!("{report}");
    assert!(over.is_empty(), "past the tolerance: {over:?}\n{report}");
}
