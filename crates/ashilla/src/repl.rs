// SPDX-License-Identifier: MPL-2.0

//! A REPL for a host to offer, the same path as
//! `luau-spike/src/repl.rs`, shorter: a line is source, read and
//! compiled by the package's own compiler and run in the package's
//! engine, under the line's budgets.
//!
//! The Luau spike needed a separate VM with no capability to compile
//! Fennel, because Fennel's macros are Lua code that runs at compile
//! time. Here macros are `syntax-rules` templates: expanding them runs
//! no code, so the compiler holds nothing to protect, and needs no VM
//! of its own. There is no bytecode format to load: the only way in is
//! source text.

use std::time::Duration;

use crate::{Data, Error, Package};

/// Wall-clock budget for one line.
pub const LINE_BUDGET: Duration = Duration::from_secs(1);
/// Fuel for one line: reading, expanding, compiling and running it.
pub const LINE_FUEL: u64 = 50_000_000;

/// Evaluates one line in `package`, as a new version of its module:
/// a `define` replaces the definition for everything that calls it.
pub fn eval(line: &str, package: &mut Package) -> Result<Data, Error> {
    let fuel = package.fuel();
    package.set_fuel(LINE_FUEL);
    let result = package.with_budget(LINE_BUDGET, |p| p.run(line)).value;
    package.set_fuel(fuel);
    result
}
