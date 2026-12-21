//! Any text through the reader: it returns forms or a syntax error,
//! and never panics or overflows the stack.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(source) = std::str::from_utf8(data) {
        let _ = lisp_spike::read_only(source);
    }
});
