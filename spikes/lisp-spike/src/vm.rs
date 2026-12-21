//! The machine: one engine's state and its run loop.
//!
//! The call stack is a `Vec` of frames, not Rust's stack, so:
//!
//! - a tail call replaces the current frame, and deep recursion costs
//!   memory, which is charged to the package's budget like any other;
//! - at every instruction the loop burns one unit of fuel and checks
//!   the interrupt flag, which nothing in the language can clear;
//! - every value the program can still reach is in the machine (the
//!   value stack, the frames, the globals), so the collector can run
//!   at any instruction boundary.
//!
//! Errors the package raises (`error`, `raise`, a builtin's type
//! error) can be caught with `try`. Running out of fuel or memory and
//! the host's interrupt can't: they unwind the whole call.

use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::builtins::{Action, BUILTINS};
use crate::compile::{CErr, Compiler, Mode, Op, Proto, Slots, Specials};
use crate::error::Error;
use crate::expand::Rules;
use crate::heap::{HEADER, Heap, SLOT};
use crate::host::{CapId, Host};
use crate::reader::{Datum, Sym, Symbols, read_all};
use crate::value::{Handle, Key, Obj, Value};

/// Charged per call frame.
pub(crate) const FRAME_BYTES: usize = 128;
/// Charged per entry in the capability list.
pub(crate) const CAP_BYTES: usize = 64;
/// Charged per compiled function, besides its code, constants and
/// quoted data.
pub(crate) const PROTO_BYTES: usize = 128;
/// Charged per symbol, besides its name.
pub(crate) const SYM_BYTES: usize = 64;

/// The base library written in the language itself.
const PRELUDE: &str = include_str!("prelude.scm");

pub(crate) enum Fault {
    /// Catchable: a message.
    Error(String),
    /// Catchable: a value the package raised.
    Raise(Value),
    /// Not catchable.
    Fatal(Error),
}

impl Fault {
    pub(crate) fn internal(what: &str) -> Fault {
        Fault::Fatal(Error::Internal(what.to_string()))
    }
}

impl From<CErr> for Fault {
    fn from(e: CErr) -> Fault {
        match e {
            CErr::Msg(m) => Fault::Error(m),
            CErr::Fuel => Fault::Fatal(Error::OutOfFuel),
            CErr::Interrupted => Fault::Fatal(Error::Interrupted),
        }
    }
}

pub(crate) fn compile_error(e: CErr) -> Error {
    match e {
        CErr::Msg(m) => Error::Compile(m),
        CErr::Fuel => Error::OutOfFuel,
        CErr::Interrupted => Error::Interrupted,
    }
}

struct Frame {
    proto: Rc<Proto>,
    pc: usize,
    env: Option<Handle>,
    base: usize,
}

struct TryRec {
    frames: usize,
    stack: usize,
    env: Option<Handle>,
    handler: Value,
    resume: usize,
}

/// A module's code: its globals and macros. Replaced whole by the host,
/// never changed in place by the package.
pub(crate) type Version = (Vec<Option<Value>>, HashMap<Sym, Rc<Rules>>);

pub(crate) struct Machine {
    pub(crate) heap: Heap,
    pub(crate) syms: Symbols,
    pub(crate) sp: Specials,
    pub(crate) slots: Slots,
    /// Builtins and the prelude, by slot: the same for every module.
    pub(crate) base: Vec<Option<Value>>,
    pub(crate) globals: Vec<Option<Value>>,
    pub(crate) macros: HashMap<Sym, Rc<Rules>>,
    /// The version being replaced while a new one loads.
    saved: Option<Version>,
    stack: Vec<Value>,
    frames: Vec<Frame>,
    tries: Vec<TryRec>,
    argbuf: Vec<Value>,
    pub(crate) fuel: u64,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) host: Host,
    pub(crate) name: String,
    /// This engine's capabilities: `Value::Cap(i)` is `clist[i]`.
    pub(crate) clist: Vec<CapId>,
    /// The package's state, kept across versions.
    pub(crate) state: Value,
    /// The package's capabilities by name, as its chunks receive them.
    pub(crate) caps: Value,
    /// Values the host holds (procedures it was handed).
    pub(crate) pinned: Vec<Value>,
    /// Every function this engine compiled, with what it is charged.
    /// Code lives outside the heap, as long as a closure, a frame or a
    /// chunk holds it; a collection drops the entries of dead code.
    code: Vec<(Weak<Proto>, usize)>,
    code_bytes: usize,
}

impl Machine {
    pub(crate) fn new(
        name: &str,
        host: Host,
        memory: usize,
        stop: Arc<AtomicBool>,
    ) -> Result<Machine, Error> {
        let mut syms = Symbols::default();
        let sp = Specials::new(&mut syms);
        let mut slots = Slots::default();
        let mut base = Vec::new();
        for (i, b) in BUILTINS.iter().enumerate() {
            let slot = slots.get_or_add(syms.intern(b.name)) as usize;
            if base.len() <= slot {
                base.resize(slot + 1, None);
            }
            base[slot] = Some(Value::Builtin(i as u16));
        }
        let mut m = Machine {
            heap: Heap::new(memory),
            syms,
            sp,
            slots,
            base,
            globals: Vec::new(),
            macros: HashMap::new(),
            saved: None,
            stack: Vec::new(),
            frames: Vec::new(),
            tries: Vec::new(),
            argbuf: Vec::new(),
            fuel: 10_000_000,
            stop,
            host,
            name: name.to_string(),
            clist: Vec::new(),
            state: Value::Nil,
            caps: Value::Nil,
            pinned: Vec::new(),
            code: Vec::new(),
            code_bytes: 0,
        };
        let forms = read_all(PRELUDE, &mut m.syms).map_err(Error::Syntax)?;
        let mut no_macros = HashMap::new();
        let params = [m.syms.intern("caps"), m.syms.intern("state")];
        let proto = m
            .compile(&params, &forms, Mode::Prelude, &mut no_macros)
            .map_err(compile_error)?;
        m.call_chunk(proto)?;
        for (slot, v) in std::mem::take(&mut m.globals).into_iter().enumerate() {
            if let Some(v) = v {
                if m.base.len() <= slot {
                    m.base.resize(slot + 1, None);
                }
                m.base[slot] = Some(v);
            }
        }
        m.ensure(2 * HEADER).map_err(fatal)?;
        m.state = Value::Obj(m.heap.alloc(Obj::Map(HashMap::new())));
        m.caps = Value::Obj(m.heap.alloc(Obj::Map(HashMap::new())));
        m.account()?;
        Ok(m)
    }

    pub(crate) fn compile(
        &mut self,
        params: &[Sym],
        forms: &[Datum],
        mode: Mode,
        macros: &mut HashMap<Sym, Rc<Rules>>,
    ) -> Result<Rc<Proto>, CErr> {
        let proto = Compiler::new(
            &mut self.syms,
            &mut self.slots,
            macros,
            &self.base,
            &self.sp,
            mode,
            &mut self.fuel,
            &self.stop,
        )
        .chunk(params, forms)?;
        self.register(&proto);
        Ok(proto)
    }

    /// Charges a compiled function and the ones inside it, each for as
    /// long as it lives.
    fn register(&mut self, proto: &Rc<Proto>) {
        let own = PROTO_BYTES
            + proto.name.len()
            + proto.code.len() * std::mem::size_of::<Op>()
            + proto.consts.len() * SLOT
            + proto.quotes.iter().map(datum_bytes).sum::<usize>()
            + proto.protos.len() * SLOT;
        self.code.push((Rc::downgrade(proto), own));
        self.code_bytes += own;
        for inner in &proto.protos {
            self.register(inner);
        }
    }

    /// What lives outside the heap's objects and is charged with them.
    fn other_bytes(&self) -> usize {
        self.syms.len() * SYM_BYTES
            + self.syms.name_bytes()
            + self.clist.len() * CAP_BYTES
            + self.code_bytes
    }

    /// Charges the symbol table, names included, and the capability
    /// list. Neither shrinks while the engine lives.
    pub(crate) fn account(&mut self) -> Result<(), Error> {
        self.heap.other = self.other_bytes();
        if self.heap.fits(0) {
            Ok(())
        } else {
            self.collect();
            if self.heap.fits(0) {
                Ok(())
            } else {
                Err(Error::OutOfMemory)
            }
        }
    }

    /// Reads, compiles and runs a chunk of the package's source as a
    /// new version of its module: the current globals and macros plus
    /// what the chunk defines, or (`replace`) only what it defines. If
    /// anything fails, the version before stays.
    pub(crate) fn chunk(&mut self, source: &str, replace: bool) -> Result<Value, Error> {
        let forms = read_all(source, &mut self.syms).map_err(Error::Syntax)?;
        let mut macros = if replace {
            HashMap::new()
        } else {
            self.macros.clone()
        };
        let params = [self.syms.intern("caps"), self.syms.intern("state")];
        let proto = self
            .compile(&params, &forms, Mode::Module, &mut macros)
            .map_err(compile_error)?;
        self.account()?;
        let globals = if replace {
            Vec::new()
        } else {
            self.globals.clone()
        };
        let old_globals = std::mem::replace(&mut self.globals, globals);
        let old_macros = std::mem::replace(&mut self.macros, macros);
        self.saved = Some((old_globals, old_macros));
        let result = self.call_chunk(proto);
        if let Some((old_globals, old_macros)) = self.saved.take()
            && result.is_err()
        {
            self.globals = old_globals;
            self.macros = old_macros;
        }
        result
    }

    fn call_chunk(&mut self, proto: Rc<Proto>) -> Result<Value, Error> {
        self.ensure(HEADER).map_err(fatal)?;
        let f = Value::Obj(self.heap.alloc(Obj::Closure(proto, None)));
        let (caps, state) = (self.caps, self.state);
        self.apply(f, &[caps, state])
    }

    /// The value of a global (or base) name, as the host looks it up.
    pub(crate) fn lookup(&mut self, name: &str) -> Option<Value> {
        let slot = self.slots.get(self.syms.intern(name))? as usize;
        match self.globals.get(slot) {
            Some(Some(v)) => Some(*v),
            _ => self.base.get(slot).copied().flatten(),
        }
    }

    /// Makes room for `bytes`, collecting if it must. Only called where
    /// every live value is rooted.
    pub(crate) fn ensure(&mut self, bytes: usize) -> Result<(), Fault> {
        if self.heap.fits(bytes) {
            return Ok(());
        }
        self.collect();
        if self.heap.fits(bytes) {
            Ok(())
        } else {
            Err(Fault::Fatal(Error::OutOfMemory))
        }
    }

    pub(crate) fn burn(&mut self, n: u64) -> Result<(), Fault> {
        self.fuel = self
            .fuel
            .checked_sub(n)
            .ok_or(Fault::Fatal(Error::OutOfFuel))?;
        Ok(())
    }

    pub(crate) fn collect(&mut self) {
        let mut roots: Vec<Value> = Vec::new();
        roots.extend(&self.stack);
        roots.extend(&self.argbuf);
        roots.extend(self.globals.iter().flatten());
        roots.extend(self.base.iter().flatten());
        if let Some((globals, _)) = &self.saved {
            roots.extend(globals.iter().flatten());
        }
        roots.push(self.state);
        roots.push(self.caps);
        roots.extend(&self.pinned);
        for f in &self.frames {
            roots.extend(f.env.map(Value::Obj));
        }
        for t in &self.tries {
            roots.push(t.handler);
            roots.extend(t.env.map(Value::Obj));
        }
        self.heap.collect(roots);
        // Code no closure or frame holds any more is gone with them.
        self.code.retain(|(proto, _)| proto.strong_count() > 0);
        self.code_bytes = self.code.iter().map(|(_, bytes)| bytes).sum();
        self.heap.other = self.other_bytes();
    }

    /// Calls `f` with `args` and runs to the end.
    pub(crate) fn apply(&mut self, f: Value, args: &[Value]) -> Result<Value, Error> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(Error::Interrupted);
        }
        self.reset();
        self.stack.push(f);
        self.stack.extend_from_slice(args);
        let result = self.drive(args.len());
        self.reset();
        result
    }

    fn reset(&mut self) {
        self.stack.clear();
        self.frames.clear();
        self.tries.clear();
        self.heap.stack = 0;
    }

    fn drive(&mut self, argc: usize) -> Result<Value, Error> {
        let mut step = self.call(argc, false);
        loop {
            if let Err(fault) = step {
                self.unwind(fault)?;
            }
            if self.frames.is_empty() {
                return Ok(self.pop());
            }
            step = self.run();
        }
    }

    /// Hands a catchable error to the innermost `try`, or gives up.
    fn unwind(&mut self, mut fault: Fault) -> Result<(), Error> {
        loop {
            let raised = match fault {
                Fault::Fatal(e) => return Err(e),
                Fault::Error(m) => Err(m),
                Fault::Raise(v) => Ok(v),
            };
            let Some(rec) = self.tries.pop() else {
                return Err(Error::Raised(match raised {
                    Err(m) => m,
                    Ok(v) => self.repr(v, 200),
                }));
            };
            self.frames.truncate(rec.frames);
            self.stack.truncate(rec.stack);
            let Some(top) = self.frames.last_mut() else {
                return Err(Error::Internal("a try without its frame".into()));
            };
            top.pc = rec.resume;
            top.env = rec.env;
            self.stack.push(rec.handler);
            let value = match raised {
                Ok(v) => v,
                Err(m) => {
                    if let Err(f) = self.ensure(HEADER + m.len()) {
                        fault = f;
                        continue;
                    }
                    Value::Obj(self.heap.alloc(Obj::Str(m.into())))
                }
            };
            self.stack.push(value);
            match self.call(1, false) {
                Ok(()) => return Ok(()),
                Err(f) => fault = f,
            }
        }
    }

    fn pop(&mut self) -> Value {
        self.stack.pop().unwrap_or(Value::Unspecified)
    }

    fn jump(&mut self, target: u32) {
        if let Some(f) = self.frames.last_mut() {
            f.pc = target as usize;
        }
    }

    fn run(&mut self) -> Result<(), Fault> {
        loop {
            if self.heap.wants_gc() {
                self.collect();
            }
            if self.fuel == 0 {
                return Err(Fault::Fatal(Error::OutOfFuel));
            }
            self.fuel -= 1;
            if self.stop.load(Ordering::Relaxed) {
                return Err(Fault::Fatal(Error::Interrupted));
            }
            let Some(frame) = self.frames.last_mut() else {
                return Ok(());
            };
            let Some(&op) = frame.proto.code.get(frame.pc) else {
                return Err(Fault::internal("ran past the end of a function"));
            };
            frame.pc += 1;
            let env = frame.env;
            match op {
                Op::Const(i) => {
                    let v = frame.proto.consts[i as usize];
                    self.stack.push(v);
                }
                Op::Quote(i) => {
                    let d = frame.proto.quotes[i as usize].clone();
                    let v = self.materialize(&d)?;
                    self.stack.push(v);
                }
                Op::Local(d, i) => {
                    let v = self.local(env, d, i)?;
                    self.stack.push(v);
                }
                Op::SetLocal(d, i) => {
                    let v = self.pop();
                    self.set_local(env, d, i, v)?;
                }
                Op::Global(s) => {
                    let v = self.global(s)?;
                    self.stack.push(v);
                }
                Op::Base(s) => {
                    let v = match self.base.get(s as usize) {
                        Some(Some(v)) => *v,
                        _ => {
                            return Err(Fault::Error(format!(
                                "unbound variable: {}",
                                self.slot_name(s)
                            )));
                        }
                    };
                    self.stack.push(v);
                }
                Op::DefGlobal(s) => {
                    let v = self.pop();
                    let s = s as usize;
                    if self.globals.len() <= s {
                        self.globals.resize(s + 1, None);
                    }
                    self.globals[s] = Some(v);
                    self.stack.push(Value::Unspecified);
                }
                Op::Jump(t) => self.jump(t),
                Op::JumpIfFalse(t) => {
                    if self.pop() == Value::Bool(false) {
                        self.jump(t);
                    }
                }
                Op::JumpIfFalseElsePop(t) => {
                    if self.stack.last() == Some(&Value::Bool(false)) {
                        self.jump(t);
                    } else {
                        self.stack.pop();
                    }
                }
                Op::JumpIfTrueElsePop(t) => {
                    if self.stack.last() != Some(&Value::Bool(false)) {
                        self.jump(t);
                    } else {
                        self.stack.pop();
                    }
                }
                Op::Closure(i) => {
                    let p = frame.proto.protos[i as usize].clone();
                    self.ensure(HEADER)?;
                    let h = self.heap.alloc(Obj::Closure(p, env));
                    self.stack.push(Value::Obj(h));
                }
                Op::Call(n) => self.call(n as usize, false)?,
                Op::TailCall(n) => self.call(n as usize, true)?,
                Op::Return => self.ret(),
                Op::Pop => {
                    self.stack.pop();
                }
                Op::PushEnv(n, size) => {
                    let (n, size) = (n as usize, size as usize);
                    self.ensure(HEADER + SLOT * size)?;
                    let start = self.stack.len().saturating_sub(n);
                    let mut slots = Vec::with_capacity(size);
                    slots.extend(self.stack.drain(start..));
                    slots.resize(size, Value::Unspecified);
                    let h = self.heap.alloc(Obj::Env(slots, env));
                    if let Some(f) = self.frames.last_mut() {
                        f.env = Some(h);
                    }
                }
                Op::PopEnv => {
                    let parent = self.env_parent(env)?;
                    if let Some(f) = self.frames.last_mut() {
                        f.env = parent;
                    }
                }
                Op::TryStart(resume) => {
                    let handler = self.pop();
                    self.tries.push(TryRec {
                        frames: self.frames.len(),
                        stack: self.stack.len(),
                        env,
                        handler,
                        resume: resume as usize,
                    });
                }
                Op::TryEnd => {
                    self.tries.pop();
                }
                Op::Prim(p, slot, tail) => {
                    let n = self.stack.len();
                    if n < 2 {
                        return Err(Fault::internal("operator without arguments"));
                    }
                    let shadowed = matches!(self.globals.get(slot as usize), Some(Some(_)));
                    let fast = match (shadowed, self.stack[n - 2], self.stack[n - 1]) {
                        (false, Value::Int(a), Value::Int(b)) => p.apply(a, b),
                        _ => None,
                    };
                    if let Some(v) = fast {
                        self.stack.truncate(n - 2);
                        self.stack.push(v);
                        if tail && !self.frames.is_empty() {
                            self.ret();
                        }
                    } else {
                        let f = self.global(slot)?;
                        self.stack.insert(n - 2, f);
                        self.call(2, tail)?;
                    }
                }
            }
        }
    }

    fn ret(&mut self) {
        let v = self.pop();
        if let Some(f) = self.frames.pop() {
            self.stack.truncate(f.base);
        }
        self.stack.push(v);
        self.heap.stack = self.frames.len() * FRAME_BYTES;
    }

    /// Calls the procedure below `argc` arguments on the stack. In tail
    /// position the callee replaces the current frame.
    fn call(&mut self, argc: usize, tail: bool) -> Result<(), Fault> {
        let fpos = self.stack.len() - argc - 1;
        let f = self.stack[fpos];
        let (proto, parent) = match f {
            Value::Builtin(id) => return self.call_builtin(id, fpos, tail),
            Value::Obj(h) => match self.heap.get(h) {
                Some(Obj::Closure(p, e)) => (p.clone(), *e),
                _ => return Err(Fault::Error(format!("not a procedure: {}", self.brief(f)))),
            },
            _ => return Err(Fault::Error(format!("not a procedure: {}", self.brief(f)))),
        };
        if argc < proto.nparams || (!proto.rest && argc > proto.nparams) {
            return Err(Fault::Error(format!(
                "{}: expected {}{} argument(s), got {argc}",
                proto.name,
                if proto.rest { "at least " } else { "" },
                proto.nparams
            )));
        }
        let extra = argc - proto.nparams;
        let frame_bytes = if tail { 0 } else { FRAME_BYTES };
        let rest_bytes = if proto.rest { HEADER * extra } else { 0 };
        self.ensure(HEADER + SLOT * proto.frame_size + rest_bytes + frame_bytes)?;
        let args = fpos + 1;
        let mut rest = Value::Nil;
        if proto.rest {
            for i in (0..extra).rev() {
                let car = self.stack[args + proto.nparams + i];
                rest = Value::Obj(self.heap.alloc(Obj::Pair(car, rest)));
            }
        }
        let mut slots = Vec::with_capacity(proto.frame_size);
        slots.extend_from_slice(&self.stack[args..args + proto.nparams]);
        if proto.rest {
            slots.push(rest);
        }
        slots.resize(proto.frame_size, Value::Unspecified);
        let env = Some(self.heap.alloc(Obj::Env(slots, parent)));
        match self.frames.last_mut() {
            Some(top) if tail => {
                let base = top.base;
                self.stack.truncate(base);
                *top = Frame {
                    proto,
                    pc: 0,
                    env,
                    base,
                };
            }
            _ => {
                self.stack.truncate(fpos);
                self.frames.push(Frame {
                    proto,
                    pc: 0,
                    env,
                    base: fpos,
                });
            }
        }
        self.heap.stack = self.frames.len() * FRAME_BYTES;
        Ok(())
    }

    fn call_builtin(&mut self, id: u16, fpos: usize, tail: bool) -> Result<(), Fault> {
        let Some(b) = BUILTINS.get(id as usize) else {
            return Err(Fault::internal("unknown builtin"));
        };
        // The arguments stay on the stack (rooted) until it returns.
        let mut args = std::mem::take(&mut self.argbuf);
        args.clear();
        args.extend_from_slice(&self.stack[fpos + 1..]);
        let result = (b.f)(self, &args);
        args.clear();
        self.argbuf = args;
        match result? {
            Action::Value(v) => {
                self.stack.truncate(fpos);
                self.stack.push(v);
                if tail && !self.frames.is_empty() {
                    self.ret();
                }
                Ok(())
            }
            Action::Call(g, gargs) => {
                self.stack.truncate(fpos);
                self.stack.push(g);
                let n = gargs.len();
                self.stack.extend(gargs);
                self.call(n, tail)
            }
        }
    }

    fn env_parent(&self, env: Option<Handle>) -> Result<Option<Handle>, Fault> {
        match env.and_then(|h| self.heap.get(h)) {
            Some(Obj::Env(_, parent)) => Ok(*parent),
            _ => Err(Fault::internal("not an environment")),
        }
    }

    fn env_at(&self, mut env: Option<Handle>, depth: u16) -> Result<Handle, Fault> {
        for _ in 0..depth {
            env = self.env_parent(env)?;
        }
        env.ok_or_else(|| Fault::internal("no environment"))
    }

    fn local(&self, env: Option<Handle>, depth: u16, i: u16) -> Result<Value, Fault> {
        let h = self.env_at(env, depth)?;
        match self.heap.get(h) {
            Some(Obj::Env(slots, _)) => slots
                .get(i as usize)
                .copied()
                .ok_or_else(|| Fault::internal("no such local")),
            _ => Err(Fault::internal("not an environment")),
        }
    }

    fn set_local(
        &mut self,
        env: Option<Handle>,
        depth: u16,
        i: u16,
        v: Value,
    ) -> Result<(), Fault> {
        let h = self.env_at(env, depth)?;
        match self.heap.get_mut(h) {
            Some(Obj::Env(slots, _)) => match slots.get_mut(i as usize) {
                Some(slot) => {
                    *slot = v;
                    Ok(())
                }
                None => Err(Fault::internal("no such local")),
            },
            _ => Err(Fault::internal("not an environment")),
        }
    }

    fn global(&self, s: u32) -> Result<Value, Fault> {
        let i = s as usize;
        if let Some(Some(v)) = self.globals.get(i) {
            return Ok(*v);
        }
        if let Some(Some(v)) = self.base.get(i) {
            return Ok(*v);
        }
        Err(Fault::Error(format!(
            "unbound variable: {}",
            self.slot_name(s)
        )))
    }

    fn slot_name(&self, s: u32) -> &str {
        self.slots
            .names
            .get(s as usize)
            .map_or("?", |sym| self.syms.name(*sym))
    }

    /// A fresh copy of a quoted datum in the heap.
    pub(crate) fn materialize(&mut self, d: &Datum) -> Result<Value, Fault> {
        self.ensure(datum_bytes(d))?;
        Ok(self.build(d))
    }

    fn build(&mut self, d: &Datum) -> Value {
        match d {
            Datum::Nil => Value::Nil,
            Datum::Bool(b) => Value::Bool(*b),
            Datum::Int(n) => Value::Int(*n),
            Datum::Sym(s) => Value::Sym(self.syms.root(*s)),
            Datum::Str(s) => Value::Obj(self.heap.alloc(Obj::Str(s.clone()))),
            Datum::List(items, tail) => {
                let mut v = match tail {
                    Some(t) => self.build(t),
                    None => Value::Nil,
                };
                for x in items.iter().rev() {
                    let car = self.build(x);
                    v = Value::Obj(self.heap.alloc(Obj::Pair(car, v)));
                }
                v
            }
            Datum::Vector(items) => {
                let values = items.iter().map(|x| self.build(x)).collect();
                Value::Obj(self.heap.alloc(Obj::Vector(values)))
            }
        }
    }

    /// The written form of a value, cut at `budget` characters.
    pub(crate) fn repr(&self, v: Value, budget: usize) -> String {
        let mut out = String::new();
        let mut left = budget;
        self.write(v, &mut out, 0, &mut left);
        if left == 0 {
            out.push_str("...");
        }
        out
    }

    pub(crate) fn brief(&self, v: Value) -> String {
        self.repr(v, 60)
    }

    fn write(&self, v: Value, out: &mut String, depth: usize, left: &mut usize) {
        if *left == 0 {
            return;
        }
        if depth > 32 {
            out.push_str("...");
            *left = 0;
            return;
        }
        let before = out.len();
        match v {
            Value::Nil => out.push_str("()"),
            Value::Unspecified => out.push_str("#<unspecified>"),
            Value::Bool(true) => out.push_str("#t"),
            Value::Bool(false) => out.push_str("#f"),
            Value::Int(n) => out.push_str(&n.to_string()),
            Value::Sym(s) => out.push_str(self.syms.name(s)),
            Value::Builtin(id) => {
                let name = BUILTINS.get(id as usize).map_or("?", |b| b.name);
                out.push_str(&format!("#<procedure {name}>"));
            }
            Value::Cap(_) => out.push_str("#<capability>"),
            Value::Obj(h) => match self.heap.get(h) {
                None => out.push_str("#<stale>"),
                Some(Obj::Str(s)) => {
                    out.push('"');
                    for c in s.chars() {
                        match c {
                            '"' => out.push_str("\\\""),
                            '\\' => out.push_str("\\\\"),
                            '\n' => out.push_str("\\n"),
                            '\t' => out.push_str("\\t"),
                            '\r' => out.push_str("\\r"),
                            '\0' => out.push_str("\\0"),
                            c => out.push(c),
                        }
                        if out.len() - before >= *left {
                            break;
                        }
                    }
                    out.push('"');
                }
                Some(Obj::Pair(..)) => {
                    out.push('(');
                    let mut cur = v;
                    let mut first = true;
                    loop {
                        match cur {
                            Value::Nil => break,
                            Value::Obj(h) => match self.heap.get(h) {
                                Some(Obj::Pair(a, d)) => {
                                    if !first {
                                        out.push(' ');
                                    }
                                    first = false;
                                    self.write(*a, out, depth + 1, left);
                                    if *left == 0 {
                                        return;
                                    }
                                    cur = *d;
                                }
                                _ => {
                                    out.push_str(" . ");
                                    self.write(cur, out, depth + 1, left);
                                    break;
                                }
                            },
                            other => {
                                out.push_str(" . ");
                                self.write(other, out, depth + 1, left);
                                break;
                            }
                        }
                    }
                    out.push(')');
                }
                Some(Obj::Vector(xs)) => {
                    out.push_str("#(");
                    for (i, x) in xs.iter().enumerate() {
                        if i > 0 {
                            out.push(' ');
                        }
                        self.write(*x, out, depth + 1, left);
                        if *left == 0 {
                            return;
                        }
                    }
                    out.push(')');
                }
                Some(Obj::Map(m)) => out.push_str(&format!("#<map of {}>", m.len())),
                Some(Obj::Closure(p, _)) => out.push_str(&format!("#<procedure {}>", p.name)),
                Some(Obj::Env(..)) => out.push_str("#<environment>"),
            },
        }
        *left = left.saturating_sub(out.len() - before);
    }

    /// The text of a string value.
    pub(crate) fn str_of(&self, v: Value, who: &str) -> Result<Rc<str>, Fault> {
        match v {
            Value::Obj(h) => match self.heap.get(h) {
                Some(Obj::Str(s)) => Ok(s.clone()),
                _ => Err(Fault::Error(format!(
                    "{who}: expected a string, got {}",
                    self.brief(v)
                ))),
            },
            _ => Err(Fault::Error(format!(
                "{who}: expected a string, got {}",
                self.brief(v)
            ))),
        }
    }

    pub(crate) fn key(&self, v: Value, who: &str) -> Result<Key, Fault> {
        match v {
            Value::Bool(b) => Ok(Key::Bool(b)),
            Value::Int(n) => Ok(Key::Int(n)),
            Value::Sym(s) => Ok(Key::Sym(s)),
            Value::Obj(h) => match self.heap.get(h) {
                Some(Obj::Str(s)) => Ok(Key::Str(s.clone())),
                _ => Err(Fault::Error(format!(
                    "{who}: map keys are booleans, integers, symbols or strings, not {}",
                    self.brief(v)
                ))),
            },
            _ => Err(Fault::Error(format!(
                "{who}: map keys are booleans, integers, symbols or strings, not {}",
                self.brief(v)
            ))),
        }
    }

    /// Adds a capability to this engine's list; returns its value.
    pub(crate) fn add_cap(&mut self, id: CapId) -> Result<Value, Error> {
        self.ensure(CAP_BYTES).map_err(fatal)?;
        self.clist.push(id);
        self.account()?;
        Ok(Value::Cap(self.clist.len() as u32 - 1))
    }

    /// Adds a capability and names it in the map the package's chunks
    /// receive as `caps`.
    pub(crate) fn add_named_cap(&mut self, name: &str, id: CapId) -> Result<Value, Error> {
        let key = Key::Sym(self.syms.intern(name));
        self.ensure(key.bytes()).map_err(fatal)?;
        let cap = self.add_cap(id)?;
        if let Value::Obj(h) = self.caps
            && let Some(Obj::Map(m)) = self.heap.get_mut(h)
        {
            let bytes = key.bytes();
            if m.insert(key, cap).is_none() {
                self.heap.grow(h, bytes);
            }
        }
        Ok(cap)
    }
}

pub(crate) fn fatal(f: Fault) -> Error {
    match f {
        Fault::Fatal(e) => e,
        Fault::Error(m) => Error::Raised(m),
        Fault::Raise(_) => Error::Raised("a value was raised".into()),
    }
}

/// What materializing a datum is charged.
pub(crate) fn datum_bytes(d: &Datum) -> usize {
    match d {
        Datum::Str(s) => HEADER + s.len(),
        Datum::List(items, tail) => {
            items.iter().map(|x| HEADER + datum_bytes(x)).sum::<usize>()
                + tail.as_deref().map_or(0, datum_bytes)
        }
        Datum::Vector(items) => HEADER + items.iter().map(|x| SLOT + datum_bytes(x)).sum::<usize>(),
        _ => 0,
    }
}
