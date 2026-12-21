//! Luau spike: the same three questions as `spikes/steel-spike`, on
//! Luau through mlua.
//!
//! This crate is a test bench, not a feature. Nothing in ae uses it.
//! It models the same thing as the Steel spike
//! (`docs/spikes/luau.md`):
//!
//! - a [`Host`] that stands in for ae's core and owns the one real
//!   capability, reading a file (`fs.read`);
//! - a [`Package`]: one Luau VM (`mlua::Lua`, its own `lua_State` and
//!   heap) per package, with Luau's safe standard library, the host
//!   functions for the effects it declared, and then Luau's sandbox
//!   mode, which makes every global and builtin table read-only;
//! - a per-VM memory limit, and an interrupt armed by a watchdog
//!   thread.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use mlua::{Function, InterruptHandle, IntoLuaMulti, Lua, LuaOptions, StdLib, Value};

pub mod fennel;
pub mod minimap;

/// An effect a package may declare. Only `fs.read` is modelled.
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

    /// How many times any package has read a file through the host:
    /// the witness the attack tests check.
    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    fn fs_read(&self) -> impl Fn(&Lua, String) -> mlua::Result<String> + Send + 'static {
        let root = self.root.clone();
        let reads = self.reads.clone();
        move |_, relative: String| {
            let path = confine(&root, &relative).map_err(mlua::Error::runtime)?;
            reads.fetch_add(1, Ordering::SeqCst);
            std::fs::read_to_string(&path).map_err(mlua::Error::external)
        }
    }
}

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

/// The memory limit each package's VM gets unless the caller asks for
/// another one.
pub const DEFAULT_MEMORY_LIMIT: usize = 64 << 20;

/// A Luau VM as a package gets it, before sandboxing: Luau's safe
/// standard library (no `io`; `os` is only clock, date, difftime and
/// time; `debug` is only info and traceback), minus the `require` that
/// mlua installs by default, which reads modules from the file system
/// with the host's authority (`control_mlua_default_require_reads_files`).
pub fn light_vm() -> Lua {
    let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::new()).expect("a Luau VM");
    lua.globals()
        .raw_set("require", Value::Nil)
        .expect("globals are writable before the sandbox");
    lua
}

/// One package: its own VM, given only what it declared.
pub struct Package {
    pub name: String,
    pub lua: Lua,
    interrupt: InterruptHandle,
}

impl Package {
    /// Builds the package's VM, then sandboxes it and runs its source
    /// once, to define its functions.
    pub fn load(name: &str, effects: &[Effect], source: &str, host: &Host) -> Result<Self, String> {
        Self::load_with_limit(name, effects, source, host, DEFAULT_MEMORY_LIMIT)
    }

    pub fn load_with_limit(
        name: &str,
        effects: &[Effect],
        source: &str,
        host: &Host,
        memory_limit: usize,
    ) -> Result<Self, String> {
        let lua = light_vm();
        for effect in effects {
            match effect {
                Effect::FsRead => {
                    let f = lua.create_function(host.fs_read()).map_err(render)?;
                    lua.globals().raw_set("fs_read", f).map_err(render)?;
                }
            }
        }
        // From here on, globals and the builtin tables are read-only;
        // the package's own globals go to a table of its own.
        lua.sandbox(true).map_err(render)?;
        lua.set_memory_limit(memory_limit).map_err(render)?;
        let interrupt =
            lua.set_interrupt_oneshot(|_| Err(mlua::Error::runtime("interrupted by the host")));
        let package = Package {
            name: name.to_string(),
            lua,
            interrupt,
        };
        package.run(source)?;
        Ok(package)
    }

    /// Runs Luau source in the package's VM.
    pub fn run(&self, source: &str) -> Result<Value, String> {
        self.lua
            .load(source)
            .set_name(format!("={}", self.name))
            .eval::<Value>()
            .map_err(render)
    }

    /// Calls one of the package's global functions, as the host would
    /// to run a command.
    pub fn call(&self, function: &str, args: impl IntoLuaMulti) -> Result<Value, String> {
        let f: Function = self.lua.globals().get(function).map_err(render)?;
        f.call::<Value>(args).map_err(render)
    }

    /// Something another thread can use to interrupt this package.
    pub fn interrupt_handle(&self) -> InterruptHandle {
        self.interrupt.clone()
    }

    /// Runs `f` with a watchdog that interrupts the package after
    /// `budget`. A request still pending when `f` returns is cancelled.
    pub fn with_budget<R>(&self, budget: Duration, f: impl FnOnce(&Self) -> R) -> Budgeted<R> {
        let watchdog = Watchdog::arm(self.interrupt_handle(), budget);
        let started = Instant::now();
        let value = f(self);
        let elapsed = started.elapsed();
        let fired_at = watchdog.disarm();
        self.interrupt.disarm();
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
    pub elapsed: Duration,
    /// From the moment the watchdog armed the interrupt to just after
    /// the call returned. `None` if the call finished inside its budget.
    pub interrupt_latency: Option<Duration>,
}

/// A thread that arms a package's interrupt after a deadline, unless
/// disarmed first.
pub struct Watchdog {
    cancel: std::sync::mpsc::Sender<()>,
    handle: thread::JoinHandle<Option<Instant>>,
}

impl Watchdog {
    pub fn arm(interrupt: InterruptHandle, budget: Duration) -> Self {
        let (cancel, cancelled) = std::sync::mpsc::channel::<()>();
        let handle = thread::spawn(move || match cancelled.recv_timeout(budget) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => None,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                let at = Instant::now();
                interrupt.arm();
                Some(at)
            }
        });
        Watchdog { cancel, handle }
    }

    pub fn disarm(self) -> Option<Instant> {
        let _ = self.cancel.send(());
        self.handle.join().unwrap_or(None)
    }
}

/// The host's rule for anything that crosses from one package to
/// another: plain data, copied into the receiving VM.
///
/// In mlua a value belongs to one VM, so the host has to copy anyway;
/// this says what it copies: nil, booleans, numbers, strings, and
/// tables of these without metatables (depth-limited, so a cycle is
/// refused). Functions, userdata, threads and buffers are refused.
pub fn transfer(value: &Value, into: &Lua) -> Result<Value, String> {
    transfer_at(value, into, 0)
}

fn transfer_at(value: &Value, into: &Lua, depth: usize) -> Result<Value, String> {
    if depth > 32 {
        return Err("too deep, or a cycle".to_string());
    }
    Ok(match value {
        Value::Nil => Value::Nil,
        Value::Boolean(b) => Value::Boolean(*b),
        Value::Integer(i) => Value::Integer(*i),
        Value::Number(n) => Value::Number(*n),
        Value::String(s) => Value::String(into.create_string(s.as_bytes()).map_err(render)?),
        Value::Table(t) => {
            if t.metatable().is_some() {
                return Err("only plain tables cross between packages".to_string());
            }
            let copy = into.create_table().map_err(render)?;
            for pair in t.pairs::<Value, Value>() {
                let (k, v) = pair.map_err(render)?;
                copy.raw_set(
                    transfer_at(&k, into, depth + 1)?,
                    transfer_at(&v, into, depth + 1)?,
                )
                .map_err(render)?;
            }
            Value::Table(copy)
        }
        other => {
            return Err(format!(
                "only plain data crosses between packages, not a {}",
                other.type_name()
            ));
        }
    })
}

/// An error as text, for assertions and reports.
pub fn render(err: mlua::Error) -> String {
    err.to_string()
}
