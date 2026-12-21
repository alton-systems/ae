//! Steel spike: can Steel be ae's light extension tier?
//!
//! This crate is a test bench, not a feature. Nothing in ae uses it.
//! It models the smallest version of the plan in
//! `docs/spikes/steel.md`:
//!
//! - a [`Host`] that stands in for ae's core and owns the one real
//!   capability modelled here, reading a file (`fs.read`);
//! - a [`Package`], one Steel [`Engine`] per package, built from an
//!   allowlist of pure primitives plus only the host functions for the
//!   effects the package declared;
//! - a [`Watchdog`] that interrupts a runaway package through the
//!   flag Steel's VM checks before every instruction.
//!
//! The attack tests (`tests/attacks.rs`), the interrupt tests
//! (`tests/interrupt.rs`, `tests/memory.rs`) and the cost benchmark
//! (`benches/cost.rs`) are the evidence; this file is the smallest
//! host that lets them ask their questions.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use steel::SteelVal;
use steel::rerrs::SteelErr;
use steel::rvals::IntoSteelVal;
use steel::steel_vm::ThreadStateController;
use steel::steel_vm::builtin::BuiltInModule;
use steel::steel_vm::engine::Engine;
use steel::steel_vm::primitives as prims;
use steel::steel_vm::register_fn::RegisterFn;

pub mod meter;
pub mod minimap;

/// An effect a package may declare. Only `fs.read` is modelled; the
/// rest of ae's effects (ADR 0006 §1) would follow the same shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    FsRead,
}

/// The host: ae's core in miniature. It owns the real file system
/// function and decides which package gets it.
#[derive(Clone)]
pub struct Host {
    root: PathBuf,
    reads: Arc<AtomicUsize>,
}

impl Host {
    /// A host whose `fs.read` only reads files under `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Host {
            root: root.into(),
            reads: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// How many times any package has read a file through the host.
    /// The attack tests use it as the witness: an attack that
    /// succeeded would have moved this counter.
    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    /// The real capability, as a Rust closure. Only [`Package::load`]
    /// hands it to an engine, and only to one that declared
    /// [`Effect::FsRead`].
    fn fs_read(&self) -> impl Fn(String) -> Result<String, String> + 'static {
        let root = self.root.clone();
        let reads = self.reads.clone();
        move |relative: String| {
            let path = confine(&root, &relative)?;
            reads.fetch_add(1, Ordering::SeqCst);
            std::fs::read_to_string(&path).map_err(|e| e.to_string())
        }
    }
}

/// Resolves `relative` under `root`, refusing anything that would
/// leave it. Not the subject of this spike, but a real host needs it.
fn confine(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative);
    if rel.is_absolute()
        || rel
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!("outside the package's root: {relative}"));
    }
    Ok(root.join(rel))
}

/// The pure modules every package gets: data structures, numbers,
/// strings, comparison. Everything that touches the world is left
/// out: `steel/filesystem`, `steel/ports`, `steel/io`,
/// `steel/process`, `steel/tcp`, `steel/http`, `steel/threads`,
/// `steel/time`, `steel/random`, `steel/meta` (eval, module
/// reflection) and the private primitives (`%module-get%`,
/// `#%module-add`).
fn pure_modules() -> Vec<BuiltInModule> {
    [
        &prims::MAP_MODULE,
        &prims::SET_MODULE,
        &prims::LIST_MODULE,
        &prims::STRING_MODULE,
        &prims::VECTOR_MODULE,
        &prims::IDENTITY_MODULE,
        &prims::NUMBER_MODULE,
        &prims::EQUALITY_MODULE,
        &prims::ORD_MODULE,
        &prims::SYMBOL_MODULE,
        &prims::CONSTANTS_MODULE,
    ]
    .iter()
    .map(|m| m.with(|m| m.clone()))
    .collect()
}

/// A fresh engine with only pure primitives, bound one by one as
/// globals. No module object is registered: `register_module` would
/// also bind `%-builtin-module-<name>`, a value that, with the private
/// primitives, can be read and mutated from Scheme.
pub fn light_engine() -> Engine {
    let mut engine = Engine::new_raw_no_kernel();
    for module in pure_modules() {
        let values: Vec<(String, SteelVal)> = module
            .inner_map()
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        for (name, value) in values {
            engine.register_value(&name, value);
        }
    }
    engine
        .run(LIGHT_PRELUDE)
        .expect("the light prelude compiles over the pure primitives");
    engine
}

/// The light tier's own prelude (`src/prelude.scm`).
pub const LIGHT_PRELUDE: &str = include_str!("prelude.scm");

/// Steel's full engine, prelude and all: what `Engine::new()` gives.
/// Used only by the tests that show why the light tier cannot start
/// from it.
pub fn full_engine() -> Engine {
    Engine::new()
}

/// One package: its own engine, given only what it declared.
pub struct Package {
    pub name: String,
    pub engine: Engine,
    controller: ThreadStateController,
}

impl Package {
    /// Builds the package's engine and runs its source once, to
    /// define its functions.
    pub fn load(name: &str, effects: &[Effect], source: &str, host: &Host) -> Result<Self, String> {
        let mut engine = light_engine();
        for effect in effects {
            match effect {
                Effect::FsRead => {
                    engine.register_fn("fs-read", host.fs_read());
                }
            }
        }
        let controller = engine.get_thread_state_controller();
        let mut package = Package {
            name: name.to_string(),
            engine,
            controller,
        };
        package.run(source)?;
        Ok(package)
    }

    /// Runs Scheme source in the package's engine, after the host's
    /// source check ([`check_source`]).
    pub fn run(&mut self, source: &str) -> Result<Vec<SteelVal>, String> {
        check_source(source)?;
        self.run_unchecked(source)
    }

    /// Runs Scheme source without the host's source check. Only the
    /// tests that show what the check is for call this.
    pub fn run_unchecked(&mut self, source: &str) -> Result<Vec<SteelVal>, String> {
        self.engine.run(source.to_string()).map_err(|e| render(&e))
    }

    /// Calls one of the package's functions, as the host would to run
    /// a command.
    pub fn call(&mut self, function: &str, args: Vec<SteelVal>) -> Result<SteelVal, String> {
        self.engine
            .call_function_by_name_with_args(function, args)
            .map_err(|e| render(&e))
    }

    /// Something another thread can use to interrupt this package.
    pub fn controller(&self) -> ThreadStateController {
        self.controller.clone()
    }

    /// Runs `f` with a watchdog that interrupts the package after
    /// `budget`. The flag is cleared afterwards, so the engine can run
    /// again.
    pub fn with_budget<R>(
        &mut self,
        budget: Duration,
        f: impl FnOnce(&mut Self) -> R,
    ) -> Budgeted<R> {
        let watchdog = Watchdog::arm(self.controller(), budget);
        let started = Instant::now();
        let value = f(self);
        let elapsed = started.elapsed();
        let fired_at = watchdog.disarm();
        self.controller.resume();
        Budgeted {
            value,
            elapsed,
            interrupt_latency: fired_at.map(|t| t.elapsed()),
        }
    }
}

/// The result of [`Package::with_budget`].
pub struct Budgeted<R> {
    pub value: R,
    /// From the call to its return.
    pub elapsed: Duration,
    /// From the moment the watchdog raised the flag to now (just after
    /// the call returned): how long the interrupt took to land.
    /// `None` if the call finished inside its budget.
    pub interrupt_latency: Option<Duration>,
}

/// A thread that raises a package's interrupt flag after a deadline,
/// unless disarmed first.
pub struct Watchdog {
    cancel: std::sync::mpsc::Sender<()>,
    handle: thread::JoinHandle<Option<Instant>>,
}

impl Watchdog {
    pub fn arm(controller: ThreadStateController, budget: Duration) -> Self {
        let (cancel, cancelled) = std::sync::mpsc::channel::<()>();
        let handle = thread::spawn(move || match cancelled.recv_timeout(budget) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => None,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                let at = Instant::now();
                controller.interrupt();
                Some(at)
            }
        });
        Watchdog { cancel, handle }
    }

    /// Stops the watchdog; returns when it fired, if it did.
    pub fn disarm(self) -> Option<Instant> {
        let _ = self.cancel.send(());
        self.handle.join().unwrap_or(None)
    }
}

/// The host's check on package source, before Steel compiles it.
///
/// Steel's module system reads files at compile time, with the host's
/// authority: `(require "/any/path")` loads and runs any Scheme file,
/// and a file that is not Scheme leaks its first token in the compile
/// error (`tests/attacks.rs`, `require_reads_files_without_the_check`).
/// `require` is a lexer keyword, so no macro can build one that is not
/// in the source: refusing the token is enough. The other module forms
/// are refused too, though the light engine has nothing for them to
/// load.
pub fn check_source(source: &str) -> Result<(), String> {
    use steel::parser::lexer::TokenStream;
    use steel::parser::tokens::TokenType;
    const REFUSED: &[&str] = &["require-builtin", "#%require-dylib", "provide", "defmacro"];
    for token in TokenStream::new(source, true, None) {
        let token = token.map_err(|e| format!("source does not lex: {:?}", e.ty))?;
        match &token.ty {
            TokenType::Require => return Err("a package cannot require modules".to_string()),
            TokenType::Identifier(name) if REFUSED.contains(&name.resolve()) => {
                return Err(format!("a package cannot use {}", name.resolve()));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The host's rule for anything that crosses from one package to
/// another (an event, a command result): only plain data, copied.
///
/// A procedure is authority in Steel: a closure that captured `fs-read`
/// reads files for whoever calls it, and a closure run in another
/// engine reads that engine's globals by index (`tests/attacks.rs`).
/// So nothing callable, and nothing mutable, crosses.
pub fn transfer(value: &SteelVal) -> Result<SteelVal, String> {
    Ok(match value {
        SteelVal::BoolV(_)
        | SteelVal::NumV(_)
        | SteelVal::IntV(_)
        | SteelVal::Rational(_)
        | SteelVal::CharV(_)
        | SteelVal::Void
        | SteelVal::BigNum(_) => value.clone(),
        SteelVal::StringV(s) => SteelVal::StringV(s.as_str().into()),
        SteelVal::SymbolV(s) => SteelVal::SymbolV(s.as_str().into()),
        SteelVal::ListV(items) => items
            .iter()
            .map(transfer)
            .collect::<Result<Vec<SteelVal>, String>>()?
            .into_steelval()
            .map_err(|e| render(&e))?,
        SteelVal::VectorV(items) => items
            .iter()
            .map(transfer)
            .collect::<Result<Vec<SteelVal>, String>>()?
            .into_steelval()
            .map_err(|e| render(&e))?,
        other => {
            return Err(format!(
                "only plain data crosses between packages, not {}",
                kind(other)
            ));
        }
    })
}

fn kind(value: &SteelVal) -> &'static str {
    match value {
        SteelVal::Closure(_)
        | SteelVal::FuncV(_)
        | SteelVal::MutFunc(_)
        | SteelVal::BuiltIn(_)
        | SteelVal::BoxedFunction(_)
        | SteelVal::ContinuationFunction(_) => "a procedure",
        SteelVal::MutableVector(_) | SteelVal::Boxed(_) | SteelVal::HeapAllocated(_) => {
            "a mutable value"
        }
        _ => "this kind of value",
    }
}

/// An error as one line, for assertions and reports.
pub fn render(err: &SteelErr) -> String {
    err.to_string()
}
