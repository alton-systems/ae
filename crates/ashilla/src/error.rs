// SPDX-License-Identifier: MPL-2.0

use std::fmt;

/// Why a call into a package failed, as the host sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The host's interrupt was armed. No code in the package can
    /// catch it.
    Interrupted,
    /// The call used up its fuel. Not catchable either.
    OutOfFuel,
    /// The package's memory budget would be exceeded. Not catchable.
    OutOfMemory,
    /// The source text isn't well formed.
    Syntax(String),
    /// The source is well formed but isn't a program.
    Compile(String),
    /// An error the package raised, or a builtin raised for it, that
    /// nothing in the package caught.
    Raised(String),
    /// The host refused something: a value from another package, a
    /// capability it didn't make.
    Host(String),
    /// A bug in the VM: a broken invariant reported as an error
    /// instead of a panic.
    Internal(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Interrupted => write!(f, "interrupted by the host"),
            Error::OutOfFuel => write!(f, "out of fuel"),
            Error::OutOfMemory => write!(f, "out of memory"),
            Error::Syntax(m) => write!(f, "syntax error: {m}"),
            Error::Compile(m) => write!(f, "compile error: {m}"),
            Error::Raised(m) => write!(f, "error: {m}"),
            Error::Host(m) => write!(f, "refused by the host: {m}"),
            Error::Internal(m) => write!(f, "internal error: {m}"),
        }
    }
}

impl std::error::Error for Error {}
