//! Lisp spike: a small Lisp VM of ae's own, in safe Rust, asked the
//! same questions as the Steel and Luau spikes (`docs/spikes/lisp.md`).
//! ADR 0025 chose it, as the Ashilla language. The other two spikes'
//! code was removed once their tests were ported here; `lisp.md` maps
//! each of their tests to the one that replaces it.
//!
//! This crate is a test bench, not a feature. Nothing in ae uses it.
//! It is a language specialised for ae's extensions, not a general
//! Lisp:
//!
//! - a reader ([`reader`]), a compiler to a small bytecode with
//!   lexical addressing ([`compile`]) and `syntax-rules` macros
//!   ([`expand`]), which are templates: expanding one runs no code;
//! - a VM ([`vm`]) whose call stack is data, not Rust's, so every tail
//!   call is proper, recursion is bounded by the memory budget, and an
//!   interrupt or a fuel limit can stop it at any instruction;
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
pub mod minimap;
mod package;
mod reader;
pub mod repl;
pub mod tail_calls;
mod value;
mod vm;

pub use error::Error;
pub use host::{BufferId, CapId, Edit, Effect, Event, Host};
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
