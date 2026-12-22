// SPDX-License-Identifier: MPL-2.0

//! The one part of the memory accounting the types can't close:
//! builtins' temporaries.
//!
//! Everything else that grows with what a package does is typed as
//! charged storage (`src/heap.rs`), and `tests/gate.rs` shows that the
//! other ways fail to compile. A builtin, though, is Rust code, and
//! nothing in Rust's type system stops a function from calling
//! `Vec::new()`: allocation isn't something a module can be denied.
//! (Moving the builtins into a `no_std` crate of their own, with no
//! `alloc`, would do it; that is a change of crate structure, not made
//! here.)
//!
//! So it is a rule, kept by two tests:
//!
//! - this one reads `src/builtins.rs` and refuses the ways to make a
//!   plain vector or string sized by the package's data. A builtin's
//!   temporaries come from `Heap::buf` and `Heap::text` instead.
//!   Messages, made with `format!` and cut short by `Machine::brief`,
//!   are allowed;
//! - `real_heap_peak.rs` measures the real heap at its peak while
//!   builtins work, against the budget.

const FORBIDDEN: &[(&str, &str)] = &[
    ("Vec<", "a plain vector type"),
    ("Vec::", "a plain vector"),
    ("vec!", "a plain vector"),
    ("String::", "a plain string"),
    ("with_capacity", "storage reserved outside the budget"),
    (".to_vec()", "a copy into a plain vector"),
    (".to_owned()", "a copy outside the budget"),
    (".to_string()", "a copy into a plain string"),
    // Not `m.collect()`, the collector: an iterator's `collect`.
    (".collect::", "a collection outside the budget"),
    (").collect()", "a collection outside the budget"),
    (".repeat(", "a repeated copy"),
    ("Box::new", "a box outside the budget"),
];

/// The code of `source`, without comments.
fn code_lines(source: &str) -> impl Iterator<Item = (usize, &str)> {
    source.lines().enumerate().filter_map(|(i, line)| {
        let code = line.split("//").next().unwrap_or("");
        (!code.trim().is_empty()).then_some((i + 1, code))
    })
}

fn offences(source: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (n, code) in code_lines(source) {
        for (pattern, what) in FORBIDDEN {
            if code.contains(pattern) {
                found.push(format!("line {n}: {what} ({pattern}): {}", code.trim()));
            }
        }
    }
    found
}

#[test]
fn builtins_take_their_temporaries_from_the_heap() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/builtins.rs");
    let source = std::fs::read_to_string(path).unwrap();
    let found = offences(&source);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn the_check_catches_what_the_accounting_used_to_miss() {
    // `list_items` and `string-append` as they were before phase 6a.
    let before = r#"
fn list_items(m: &mut Machine, mut v: Value, who: &str) -> Result<Vec<Value>, Fault> {
    let mut out = Vec::new();
}
    let parts = a.iter().map(|v| m.str_of(*v, "string-append")).collect::<Result<Vec<_>, _>>()?;
    let mut s = String::with_capacity(total);
"#;
    assert_eq!(offences(before).len(), 6, "{:?}", offences(before));
    // Comments are not code.
    assert!(offences("// a Vec::new() in a comment").is_empty());
}
