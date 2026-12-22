// SPDX-License-Identifier: MPL-2.0

//! Ashilla: a small Lisp for extending an editor, made for ae's light
//! tier (ADR 0025), in safe Rust and with no dependency beyond `std`.
//! It grew from the Lisp spike (`docs/spikes/lisp.md`), which asked it
//! the same questions as the Steel and Luau spikes. `docs/ashilla.md`
//! describes the language for people who write it.
//!
//! **It never depends on ae.** Whatever belongs to the program that
//! embeds it (its buffers, their history, its permissions) comes in
//! through the [`Host`]: the editor lends its [`Effects`] for a call,
//! and approves and performs each use. ae is one such program
//! (`crates/ae/src/ashilla_host.rs`); CI fails if this crate gains a
//! dependency on any of ae's crates.
//!
//! It is a language specialised for extensions, not a general Lisp:
//!
//! - a reader ([`reader`]), a compiler to a small bytecode with
//!   lexical addressing ([`compile`]) and `syntax-rules` macros
//!   ([`expand`]), which are templates: expanding one runs no code;
//! - a VM ([`vm`]) whose call stack is data, not Rust's, so every tail
//!   call is proper, recursion is bounded by the memory budget, and an
//!   interrupt or a fuel limit can stop it within 64 instructions;
//! - a heap of objects reached by handles, with a mark-and-sweep
//!   collector that handles cycles ([`heap`]), charged against the
//!   package's memory budget before anything is allocated;
//! - a [`Host`] that owns every effect. A package reaches one only
//!   through a capability value it was given, and every use goes
//!   through one function, [`Host`]'s `invoke`, which checks it and
//!   records it.
//!
//! One [`Package`] is one engine: its own heap, symbols, module and
//! capability list. Nothing is shared between engines but the host.

#![forbid(unsafe_code)]

mod builtins;
mod compile;
mod error;
mod expand;
mod heap;
mod host;
pub mod locate;
pub mod minimap;
mod package;
mod reader;
pub mod repl;
pub mod tail_calls;
mod value;
mod vm;

pub use error::Error;
pub use host::{
    BufferId, CapId, Edit, Effect, Effects, Event, Host, LOG_LIMIT, LineAnswer, LineQuery,
    Selections, Text, Use, answer_lines, check_changes, check_range, check_selections,
    check_selections_after, line_break_before,
};
pub use package::{
    Budgeted, CapRef, DEFAULT_LIMITS, Data, Interrupt, Limits, Opaque, Package, Watchdog, delegate,
    transfer,
};

/// Reads `source` and returns how many top-level forms it has, or the
/// syntax error. For the reader's fuzz target.
pub fn read_only(source: &str) -> Result<usize, String> {
    let mut heap = heap::Heap::new(usize::MAX);
    match reader::read_all(source, &mut heap) {
        Ok(forms) => Ok(forms.len()),
        Err(reader::ReadError::Syntax(e)) => Err(e),
        Err(reader::ReadError::OutOfMemory) => Err("out of memory".into()),
    }
}
