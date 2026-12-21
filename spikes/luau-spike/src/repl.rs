//! Live programming: the path a Fennel REPL inside ae would take.
//!
//! 1. **Compile in a VM that holds nothing.** A [`Repl`] keeps one
//!    package with Fennel loaded and no capability at all, under its
//!    own memory limit and a time budget per line. Fennel's macros
//!    run there, so a macro that loops is interrupted and a macro
//!    that looks for authority finds none.
//! 2. **Cross as text.** What comes out is a Luau source string,
//!    copied out of the compiler VM by the host; anything else is
//!    refused.
//! 3. **Load as source into the package's VM.** The package compiles
//!    the text with Luau's own compiler ([`Package::run`], text mode)
//!    and runs it with the package's authority, as if its author had
//!    typed the Luau. Bytecode never crosses: Luau doesn't verify
//!    bytecode, and text mode refuses it.
//!
//! A line's `local`s end with the line. What should outlive it goes
//! in a global, `(global name value)`, which lands in the package's
//! own environment (sandbox mode keeps the shared one read-only).

use std::time::Duration;

use mlua::Value;

use crate::fennel::package_with_fennel;
use crate::{Host, Package};

/// The time a single line may spend compiling, macros included.
pub const COMPILE_BUDGET: Duration = Duration::from_millis(250);

/// The time a line may run in the package.
pub const RUN_BUDGET: Duration = Duration::from_secs(1);

/// The memory the compiler VM may use: Fennel itself takes about
/// 1.6 MiB.
pub const COMPILER_MEMORY_LIMIT: usize = 16 << 20;

/// A REPL session: a compiler VM with no capability, reused for every
/// line.
pub struct Repl {
    compiler: Package,
}

impl Repl {
    /// Starts the compiler VM. `host` is only needed to build a
    /// package; the compiler declares no effect, so it gets nothing
    /// from it.
    pub fn new(host: &Host) -> Result<Self, String> {
        let compiler = package_with_fennel("repl-compiler", &[], host)?;
        compiler
            .lua
            .set_memory_limit(COMPILER_MEMORY_LIMIT)
            .map_err(crate::render)?;
        Ok(Repl { compiler })
    }

    /// Fennel source to Luau source, in the compiler VM, within
    /// [`COMPILE_BUDGET`]. `allowedGlobals = false`: the compiler
    /// can't know the package's globals, so names are checked when
    /// the package runs the line, not here.
    pub fn compile(&self, line: &str) -> Result<String, String> {
        self.compiler
            .lua
            .globals()
            .set("line", line)
            .map_err(crate::render)?;
        let out = self
            .compiler
            .with_budget(COMPILE_BUDGET, |c| {
                c.run("return fennel.compileString(line, {allowedGlobals = false})")
            })
            .value?;
        // Only text leaves the compiler, copied out by the host.
        match out {
            Value::String(s) => Ok(s.to_str().map_err(crate::render)?.to_string()),
            other => Err(format!(
                "the compiler returned a {}, not source",
                other.type_name()
            )),
        }
    }

    /// Compiles `line` and runs the result in `package`, as source,
    /// within [`RUN_BUDGET`].
    pub fn eval(&self, line: &str, package: &Package) -> Result<Value, String> {
        let luau = self.compile(line)?;
        package.with_budget(RUN_BUDGET, |p| p.run(&luau)).value
    }

    /// The compiler's own package, for inspection.
    pub fn compiler(&self) -> &Package {
        &self.compiler
    }
}
