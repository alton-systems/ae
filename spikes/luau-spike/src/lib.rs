//! Luau spike: the same three questions as `spikes/steel-spike`, on
//! Luau through mlua.
//!
//! This crate is a test bench, not a feature. Nothing in ae uses it.
//! It models the same thing as the Steel spike
//! (`docs/spikes/luau.md`):
//!
//! - a [`Host`] that stands in for ae's core and owns the one real
//!   authority, reading a file (`fs.read`);
//! - an [`FsCap`]: that authority as an object (userdata) a package
//!   holds, which can be attenuated to a subdirectory but never widened;
//! - a [`Package`]: one Luau VM (`mlua::Lua`, its own `lua_State` and
//!   heap) per package, with Luau's safe standard library and then
//!   Luau's sandbox mode, which makes every global and builtin table
//!   read-only. The capabilities for the effects it declared are passed
//!   to its code as arguments, never put in any table its code can
//!   reach by name;
//! - a per-VM memory limit, and an interrupt armed by a watchdog
//!   thread.

// The host catches mlua's panics (a value passed to the wrong VM);
// with panic = "abort" it couldn't. CI also checks every profile
// (.github/scripts/check-panic-unwind.py).
#[cfg(panic = "abort")]
compile_error!("luau-spike needs panic = \"unwind\": the host catches mlua's panics");

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use mlua::chunk::ChunkMode;
use mlua::{
    Function, InterruptHandle, IntoLuaMulti, Lua, LuaOptions, MetaMethod, StdLib, Table, UserData,
    UserDataMethods, Value,
};

pub mod fennel;
pub mod minimap;
pub mod repl;
pub mod tail_calls;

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

    /// The whole of `fs.read`: every file under the host's root.
    pub fn fs_cap(&self) -> FsCap {
        FsCap {
            root: self.root.canonicalize().expect("the host's root exists"),
            reads: self.reads.clone(),
        }
    }
}

/// The capability to read files under one directory, as a package
/// holds it: a userdata with two methods, `read(path)` and
/// `sub(dir)`. Its metatable is locked by mlua (`getmetatable` gives
/// `false`), it has no fields, and a method called with anything but a
/// real `FsCap` as `self` is refused. `sub` attenuates: the result
/// reads only under `dir`, and nothing leads back from it to its
/// parent.
#[derive(Clone)]
pub struct FsCap {
    /// Canonical, so a symlink can't lead out of it.
    root: PathBuf,
    reads: Arc<AtomicUsize>,
}

impl FsCap {
    /// Reads `relative`, if it is under this capability's root after
    /// symlinks are resolved.
    pub fn read(&self, relative: &str) -> Result<String, String> {
        let path = self.resolve(relative)?;
        self.reads.fetch_add(1, Ordering::SeqCst);
        std::fs::read_to_string(&path).map_err(|e| e.to_string())
    }

    /// The same capability, narrowed to the directory `relative`.
    pub fn sub(&self, relative: &str) -> Result<FsCap, String> {
        let root = self.resolve(relative)?;
        if !root.is_dir() {
            return Err(format!("not a directory: {relative}"));
        }
        Ok(FsCap {
            root,
            reads: self.reads.clone(),
        })
    }

    fn resolve(&self, relative: &str) -> Result<PathBuf, String> {
        let path = confine(&self.root, relative)?
            .canonicalize()
            .map_err(|e| format!("{relative}: {e}"))?;
        if !path.starts_with(&self.root) {
            return Err(format!("outside the capability's root: {relative}"));
        }
        Ok(path)
    }
}

impl UserData for FsCap {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("read", |_, cap, relative: String| {
            cap.read(&relative).map_err(mlua::Error::runtime)
        });
        methods.add_method("sub", |_, cap, relative: String| {
            cap.sub(&relative).map_err(mlua::Error::runtime)
        });
        // Says what it is, not where: the root stays out of the text.
        methods.add_meta_method(MetaMethod::ToString, |_, _, ()| Ok("fs.read capability"));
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

/// What a package is given at load: a name for each capability.
pub type Grants = Vec<(&'static str, FsCap)>;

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
    effects: Vec<Effect>,
    /// The package's capabilities, by name. Created before the
    /// sandbox and kept here, on the Rust side: no global, builtin
    /// table or environment refers to it. Each chunk the host runs in
    /// the package gets it as `...`.
    caps: Table,
    interrupt: Interrupt,
}

impl Package {
    /// Builds the package's VM, grants it the whole capability for each
    /// effect it declared, sandboxes it and runs its source once, to
    /// define its functions.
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
        let grants = effects
            .iter()
            .map(|effect| match effect {
                Effect::FsRead => ("fs", host.fs_cap()),
            })
            .collect();
        Self::load_granted(name, effects, grants, source, memory_limit)
    }

    /// Like [`Package::load`], with the capabilities the host chose
    /// to grant: possibly attenuated, possibly none for an effect the
    /// package declared.
    pub fn load_granted(
        name: &str,
        effects: &[Effect],
        grants: Grants,
        source: &str,
        memory_limit: usize,
    ) -> Result<Self, String> {
        let lua = light_vm();
        let caps = lua.create_table().map_err(render)?;
        for (cap_name, cap) in grants {
            caps.raw_set(cap_name, cap).map_err(render)?;
        }
        // From here on, globals and the builtin tables are read-only;
        // the package's own globals go to a table of its own.
        lua.sandbox(true).map_err(render)?;
        lua.set_memory_limit(memory_limit).map_err(render)?;
        let interrupt = Interrupt::install(&lua);
        let package = Package {
            name: name.to_string(),
            lua,
            effects: effects.to_vec(),
            caps,
            interrupt,
        };
        package.run(source)?;
        Ok(package)
    }

    /// Whether the package declared `effect`.
    pub fn declares(&self, effect: Effect) -> bool {
        self.effects.contains(&effect)
    }

    /// Runs Luau source in the package's VM, as text, compiled by
    /// Luau's own compiler: the chunk gets the package's capabilities
    /// as `...`.
    pub fn run(&self, source: &str) -> Result<Value, String> {
        self.lua
            .load(source)
            .set_name(format!("={}", self.name))
            .set_mode(ChunkMode::Text)
            .call::<Value>(&self.caps)
            .map_err(render)
    }

    /// Calls one of the package's global functions, as the host would
    /// to run a command.
    pub fn call(&self, function: &str, args: impl IntoLuaMulti) -> Result<Value, String> {
        let f: Function = self.lua.globals().get(function).map_err(render)?;
        f.call::<Value>(args).map_err(render)
    }

    /// Something another thread can use to interrupt this package.
    pub fn interrupt_handle(&self) -> Interrupt {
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

/// A package's interrupt, which another thread can arm.
///
/// Built on mlua's one-shot interrupt, which costs nothing until it is
/// armed, but made sticky: once armed, every safepoint raises
/// "interrupted by the host" until the host disarms it. A one-shot
/// interrupt raises once, and a package can catch that one error with
/// `pcall` and carry on
/// (`control_a_one_shot_interrupt_can_be_caught_and_ignored`).
#[derive(Clone)]
pub struct Interrupt {
    handle: InterruptHandle,
    stop: Arc<AtomicBool>,
}

impl Interrupt {
    fn install(lua: &Lua) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let cell: Arc<OnceLock<InterruptHandle>> = Arc::new(OnceLock::new());
        let handle = lua.set_interrupt_oneshot({
            let stop = stop.clone();
            let cell = cell.clone();
            move |_| {
                if !stop.load(Ordering::SeqCst) {
                    return Ok(mlua::VmState::Continue);
                }
                // Raise again at the next safepoint, past any pcall.
                if let Some(handle) = cell.get() {
                    handle.arm();
                }
                Err(mlua::Error::runtime("interrupted by the host"))
            }
        });
        let _ = cell.set(handle.clone());
        Interrupt { handle, stop }
    }

    /// From now on, every safepoint in the package raises an error.
    pub fn arm(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.handle.arm();
    }

    /// Lets the package run again.
    pub fn disarm(&self) {
        self.stop.store(false, Ordering::SeqCst);
        self.handle.disarm();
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
    pub fn arm(interrupt: Interrupt, budget: Duration) -> Self {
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

/// The host's rule for a capability that one package hands to
/// another: it crosses only through the host, only if it is a real
/// [`FsCap`] (not something that looks like one), and only into a
/// package that declared the effect. The host mints a new userdata
/// for the same Rust value in the receiving VM, since a value can't
/// leave its own VM. The sender may have attenuated it first; the
/// receiver gets no more than that.
pub fn delegate(value: &Value, into: &Package) -> Result<Value, String> {
    let Value::UserData(ud) = value else {
        return Err(format!("not a capability: a {}", value.type_name()));
    };
    let cap = ud
        .borrow::<FsCap>()
        .map_err(|_| "not a capability the host made".to_string())?
        .clone();
    if !into.declares(Effect::FsRead) {
        return Err(format!("{} didn't declare fs.read", into.name));
    }
    into.lua
        .create_userdata(cap)
        .map(Value::UserData)
        .map_err(render)
}

/// An error as text, for assertions and reports.
pub fn render(err: mlua::Error) -> String {
    err.to_string()
}
