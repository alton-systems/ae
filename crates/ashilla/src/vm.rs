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
//!   at any instruction boundary;
//! - the value stack, the `try` records and the globals are working
//!   memory (`heap::Buf`): each push past what is charged charges
//!   first, so they are bounded by the budget like the heap.
//!
//! Errors the package raises (`error`, `raise`, a builtin's type
//! error) can be caught with `try`. Running out of fuel or memory and
//! the host's interrupt can't: they unwind the whole call.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::builtins::{Action, BUILTINS};
use crate::compile::{CErr, Compiler, Mode, Op, Slots, Specials};
use crate::error::Error;
use crate::expand::Rules;
use crate::heap::{
    Buf, CAP_BYTES, Code, FRAME_BYTES, Frames, HEADER, Heap, OutOfMemory, SLOT, Text, datum_bytes,
};
use crate::host::{CapId, Host};
use crate::reader::{Datum, ReadError, Sym, read_all};
use crate::value::{Handle, Key, Obj, Value};

/// The base library written in the language itself.
const PRELUDE: &str = include_str!("prelude.ashl");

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
            CErr::Memory => Fault::Fatal(Error::OutOfMemory),
        }
    }
}

impl From<OutOfMemory> for Fault {
    fn from(_: OutOfMemory) -> Fault {
        Fault::Fatal(Error::OutOfMemory)
    }
}

impl From<OutOfMemory> for Error {
    fn from(_: OutOfMemory) -> Error {
        Error::OutOfMemory
    }
}

pub(crate) fn read_error(e: ReadError) -> Error {
    match e {
        ReadError::Syntax(m) => Error::Syntax(m),
        ReadError::OutOfMemory => Error::OutOfMemory,
    }
}

pub(crate) fn compile_error(e: CErr) -> Error {
    match e {
        CErr::Msg(m) => Error::Compile(m),
        CErr::Fuel => Error::OutOfFuel,
        CErr::Interrupted => Error::Interrupted,
        CErr::Memory => Error::OutOfMemory,
    }
}

struct Frame {
    proto: Code,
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
pub(crate) type Version = (Buf<Option<Value>>, HashMap<Sym, Rc<Rules>>);

pub(crate) struct Machine {
    pub(crate) heap: Heap,
    pub(crate) sp: Specials,
    pub(crate) slots: Slots,
    /// Builtins and the prelude, by slot: the same for every module.
    pub(crate) base: Buf<Option<Value>>,
    pub(crate) globals: Buf<Option<Value>>,
    pub(crate) macros: HashMap<Sym, Rc<Rules>>,
    /// The version being replaced while a new one loads.
    saved: Option<Version>,
    stack: Buf<Value>,
    frames: Frames<Frame>,
    tries: Buf<TryRec>,
    argbuf: Buf<Value>,
    pub(crate) fuel: u64,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) host: Host,
    pub(crate) name: String,
    /// The package's state, kept across versions.
    pub(crate) state: Value,
    /// The package's capabilities by name, as its chunks receive them.
    pub(crate) caps: Value,
    /// Values the host holds (procedures it was handed).
    pub(crate) pinned: Buf<Value>,
}

impl Machine {
    pub(crate) fn new(
        name: &str,
        host: Host,
        memory: usize,
        stop: Arc<AtomicBool>,
    ) -> Result<Machine, Error> {
        let mut heap = Heap::new(memory);
        let sp = Specials::new(&mut heap)?;
        let mut slots = Slots::default();
        let mut base = heap.buf();
        for (i, b) in BUILTINS.iter().enumerate() {
            let slot = slots.get_or_add(heap.intern(b.name)?) as usize;
            if base.len() <= slot {
                base.resize(slot + 1, None)?;
            }
            base[slot] = Some(Value::Builtin(i as u16));
        }
        let mut m = Machine {
            globals: heap.buf(),
            stack: heap.buf(),
            tries: heap.buf(),
            argbuf: heap.buf(),
            pinned: heap.buf(),
            heap,
            sp,
            slots,
            base,
            macros: HashMap::new(),
            saved: None,
            frames: Frames::new(),
            fuel: 10_000_000,
            stop,
            host,
            name: name.to_string(),
            state: Value::Nil,
            caps: Value::Nil,
        };
        let forms = read_all(PRELUDE, &mut m.heap).map_err(read_error)?;
        let mut no_macros = HashMap::new();
        let params = [m.heap.intern("caps")?, m.heap.intern("state")?];
        let code = m
            .compile(&params, &forms, Mode::Prelude, &mut no_macros)
            .map_err(compile_error)?;
        m.call_chunk(code)?;
        let mut prelude = std::mem::replace(&mut m.globals, m.heap.buf());
        for (slot, v) in prelude.drain().enumerate() {
            if let Some(v) = v {
                if m.base.len() <= slot {
                    m.base.resize(slot + 1, None)?;
                }
                m.base[slot] = Some(v);
            }
        }
        m.ensure(2 * HEADER).map_err(fatal)?;
        m.state = Value::Obj(m.heap.map()?);
        m.caps = Value::Obj(m.heap.map()?);
        Ok(m)
    }

    /// Compiles `forms` as the body of a function of `params`, charged
    /// as it is built, and has the heap admit the code. If it runs out
    /// of memory, a collection makes room and it is compiled once more:
    /// the caller holds nothing unrooted.
    pub(crate) fn compile(
        &mut self,
        params: &[Sym],
        forms: &[Datum],
        mode: Mode,
        macros: &mut HashMap<Sym, Rc<Rules>>,
    ) -> Result<Code, CErr> {
        let proto = match self.compile_once(params, forms, mode, macros) {
            Err(CErr::Memory) => {
                self.collect();
                self.compile_once(params, forms, mode, macros)?
            }
            other => other?,
        };
        Ok(self.heap.admit(proto))
    }

    fn compile_once(
        &mut self,
        params: &[Sym],
        forms: &[Datum],
        mode: Mode,
        macros: &mut HashMap<Sym, Rc<Rules>>,
    ) -> Result<Rc<crate::compile::Proto>, CErr> {
        Compiler::new(
            &mut self.heap,
            &mut self.slots,
            macros,
            &self.base,
            &self.sp,
            mode,
            &mut self.fuel,
            &self.stop,
        )
        .chunk(params, forms)
    }

    /// Reads, compiles and runs a chunk of the package's source as a
    /// new version of its module: the current globals and macros plus
    /// what the chunk defines, or (`replace`) only what it defines. If
    /// anything fails, the version before stays.
    pub(crate) fn chunk(&mut self, source: &str, replace: bool) -> Result<Value, Error> {
        let (code, macros) = match self.load(source, replace) {
            Err(Error::OutOfMemory) => {
                // Symbols are interned as the chunk is read and compiled,
                // where nothing can collect; make room and try once more.
                self.collect();
                self.load(source, replace)?
            }
            other => other?,
        };
        let globals = if replace {
            self.heap.buf()
        } else {
            match self.globals.try_clone() {
                Ok(g) => g,
                Err(OutOfMemory) => {
                    self.collect();
                    self.globals.try_clone()?
                }
            }
        };
        let old_globals = std::mem::replace(&mut self.globals, globals);
        let old_macros = std::mem::replace(&mut self.macros, macros);
        self.saved = Some((old_globals, old_macros));
        let result = self.call_chunk(code);
        if let Some((old_globals, old_macros)) = self.saved.take()
            && result.is_err()
        {
            self.globals = old_globals;
            self.macros = old_macros;
        }
        result
    }

    /// Reads and compiles a chunk, against the current macros or none.
    fn load(
        &mut self,
        source: &str,
        replace: bool,
    ) -> Result<(Code, HashMap<Sym, Rc<Rules>>), Error> {
        let forms = read_all(source, &mut self.heap).map_err(read_error)?;
        let mut macros = if replace {
            HashMap::new()
        } else {
            self.macros.clone()
        };
        let params = [self.heap.intern("caps")?, self.heap.intern("state")?];
        let code = self
            .compile(&params, &forms, Mode::Module, &mut macros)
            .map_err(compile_error)?;
        Ok((code, macros))
    }

    fn call_chunk(&mut self, code: Code) -> Result<Value, Error> {
        // `chunk` takes the code by value: dropping it below releases
        // what only the call held.
        self.ensure(HEADER).map_err(fatal)?;
        let f = Value::Obj(self.heap.closure(code, None)?);
        let (caps, state) = (self.caps, self.state);
        self.apply(f, &[caps, state])
    }

    /// The value of a global (or base) name, as the host looks it up.
    pub(crate) fn lookup(&mut self, name: &str) -> Option<Value> {
        let slot = self.slots.get(self.heap.symbol(name)?)? as usize;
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
        let saved = self.saved.as_ref().map(|(g, _)| &g[..]).unwrap_or(&[]);
        let roots = self
            .stack
            .iter()
            .chain(self.argbuf.iter())
            .chain(self.pinned.iter())
            .copied()
            .chain(self.globals.iter().flatten().copied())
            .chain(self.base.iter().flatten().copied())
            .chain(saved.iter().flatten().copied())
            .chain([self.state, self.caps])
            .chain(self.frames.iter().filter_map(|f| f.env.map(Value::Obj)))
            .chain(
                self.tries
                    .iter()
                    .flat_map(|t| [Some(t.handler), t.env.map(Value::Obj)])
                    .flatten(),
            );
        self.heap.collect(roots);
    }

    /// Calls `f` with `args` and runs to the end.
    pub(crate) fn apply(&mut self, f: Value, args: &[Value]) -> Result<Value, Error> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(Error::Interrupted);
        }
        self.reset();
        self.stack.push(f)?;
        self.stack.extend_from_slice(args)?;
        let result = self.drive(args.len());
        self.reset();
        result
    }

    /// Empties the stacks between calls, and gives back what a deep
    /// call left them holding.
    fn reset(&mut self) {
        self.stack.clear();
        self.stack.shrink(1024);
        self.frames.truncate(&mut self.heap, 0);
        self.tries.clear();
        self.tries.shrink(64);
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
            self.frames.truncate(&mut self.heap, rec.frames);
            self.stack.truncate(rec.stack);
            let Some(top) = self.frames.last_mut() else {
                return Err(Error::Internal("a try without its frame".into()));
            };
            top.pc = rec.resume;
            top.env = rec.env;
            self.stack.push(rec.handler)?;
            let value = match raised {
                Ok(v) => v,
                Err(m) => {
                    if let Err(f) = self.ensure(HEADER + m.len()) {
                        fault = f;
                        continue;
                    }
                    Value::Obj(self.heap.string(m)?)
                }
            };
            self.stack.push(value)?;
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
                    self.stack.push(v)?;
                }
                Op::Quote(i) => {
                    let d = frame.proto.quotes[i as usize].clone();
                    let v = self.materialize(&d)?;
                    self.stack.push(v)?;
                }
                Op::Local(d, i) => {
                    let v = self.local(env, d, i)?;
                    self.stack.push(v)?;
                }
                Op::SetLocal(d, i) => {
                    let v = self.pop();
                    self.set_local(env, d, i, v)?;
                }
                Op::Global(s) => {
                    let v = self.global(s)?;
                    self.stack.push(v)?;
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
                    self.stack.push(v)?;
                }
                Op::DefGlobal(s) => {
                    let v = self.pop();
                    let s = s as usize;
                    if self.globals.len() <= s {
                        self.globals.resize(s + 1, None)?;
                    }
                    self.globals[s] = Some(v);
                    self.stack.push(Value::Unspecified)?;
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
                    let p = frame
                        .proto
                        .inner(i as usize)
                        .ok_or_else(|| Fault::internal("no such function"))?;
                    self.ensure(HEADER)?;
                    let h = self.heap.closure(p, env)?;
                    self.stack.push(Value::Obj(h))?;
                }
                Op::Call(n) => self.call(n as usize, false)?,
                Op::TailCall(n) => self.call(n as usize, true)?,
                Op::Return => self.ret()?,
                Op::Pop => {
                    self.stack.pop();
                }
                Op::PushEnv(n, size) => {
                    let (n, size) = (n as usize, size as usize);
                    self.ensure(HEADER + SLOT * size)?;
                    let start = self.stack.len().saturating_sub(n);
                    let h = self.heap.env(&self.stack[start..], size, env)?;
                    self.stack.truncate(start);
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
                    })?;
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
                        self.stack.push(v)?;
                        if tail && !self.frames.is_empty() {
                            self.ret()?;
                        }
                    } else {
                        let f = self.global(slot)?;
                        self.stack.insert(n - 2, f)?;
                        self.call(2, tail)?;
                    }
                }
            }
        }
    }

    fn ret(&mut self) -> Result<(), Fault> {
        let v = self.pop();
        if let Some(f) = self.frames.pop(&mut self.heap) {
            self.stack.truncate(f.base);
        }
        Ok(self.stack.push(v)?)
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
                rest = Value::Obj(self.heap.pair(car, rest)?);
            }
        }
        let params = &self.stack[args..args + proto.nparams];
        let env = Some(if proto.rest {
            let mut values = Vec::with_capacity(proto.nparams + 1);
            values.extend_from_slice(params);
            values.push(rest);
            self.heap.env(&values, proto.frame_size, parent)?
        } else {
            self.heap.env(params, proto.frame_size, parent)?
        });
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
                self.frames.push(
                    &mut self.heap,
                    Frame {
                        proto,
                        pc: 0,
                        env,
                        base: fpos,
                    },
                )?;
            }
        }
        Ok(())
    }

    fn call_builtin(&mut self, id: u16, fpos: usize, tail: bool) -> Result<(), Fault> {
        let Some(b) = BUILTINS.get(id as usize) else {
            return Err(Fault::internal("unknown builtin"));
        };
        // The arguments stay on the stack (rooted) until it returns.
        let mut args = std::mem::replace(&mut self.argbuf, self.heap.buf());
        args.clear();
        let result = match args.extend_from_slice(&self.stack[fpos + 1..]) {
            Ok(()) => (b.f)(self, &args),
            Err(e) => Err(e.into()),
        };
        args.clear();
        self.argbuf = args;
        match result? {
            Action::Value(v) => {
                self.stack.truncate(fpos);
                self.stack.push(v)?;
                if tail && !self.frames.is_empty() {
                    self.ret()?;
                }
                Ok(())
            }
            Action::Call(g, gargs) => {
                self.stack.truncate(fpos);
                self.stack.push(g)?;
                self.stack.extend_from_slice(&gargs)?;
                self.call(gargs.len(), tail)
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
        if self.heap.set_item(h, i as usize, v) {
            Ok(())
        } else {
            Err(Fault::internal("no such local"))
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
            .map_or("?", |sym| self.heap.name(*sym))
    }

    /// A fresh copy of a quoted datum in the heap.
    pub(crate) fn materialize(&mut self, d: &Datum) -> Result<Value, Fault> {
        self.ensure(datum_bytes(d))?;
        Ok(self.build(d)?)
    }

    fn build(&mut self, d: &Datum) -> Result<Value, OutOfMemory> {
        Ok(match d {
            Datum::Nil => Value::Nil,
            Datum::Bool(b) => Value::Bool(*b),
            Datum::Int(n) => Value::Int(*n),
            Datum::Sym(s) => Value::Sym(self.heap.root(*s)),
            Datum::Str(s) => Value::Obj(self.heap.string(s.clone())?),
            Datum::List(items, tail) => {
                let mut v = match tail {
                    Some(t) => self.build(t)?,
                    None => Value::Nil,
                };
                for x in items.iter().rev() {
                    let car = self.build(x)?;
                    v = Value::Obj(self.heap.pair(car, v)?);
                }
                v
            }
            Datum::Vector(items) => {
                let values = items
                    .iter()
                    .map(|x| self.build(x))
                    .collect::<Result<Vec<_>, _>>()?;
                Value::Obj(self.heap.vector_of(&values)?)
            }
        })
    }

    /// The written form of a value, cut at `budget` characters: for
    /// messages, so short.
    pub(crate) fn repr(&self, v: Value, budget: usize) -> String {
        let mut out = String::new();
        let mut left = budget;
        self.write(v, &mut out, 0, &mut left);
        if left == 0 {
            out.push_str("...");
        }
        out
    }

    /// The written form of a value into working memory, cut at
    /// `budget` characters.
    pub(crate) fn write_repr(&self, v: Value, out: &mut Text, budget: usize) -> Result<(), Fault> {
        let mut left = budget;
        let mut sink = Charged {
            text: out,
            full: false,
        };
        self.write(v, &mut sink, 0, &mut left);
        if sink.full {
            return Err(Fault::Fatal(Error::OutOfMemory));
        }
        if left == 0 {
            out.push_str("...")?;
        }
        Ok(())
    }

    pub(crate) fn brief(&self, v: Value) -> String {
        self.repr(v, 60)
    }

    fn write<W: Sink>(&self, v: Value, out: &mut W, depth: usize, left: &mut usize) {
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
            Value::Sym(s) => out.push_str(self.heap.name(s)),
            Value::Builtin(id) => {
                let name = BUILTINS.get(id as usize).map_or("?", |b| b.name);
                out.push_str("#<procedure ");
                out.push_str(name);
                out.push('>');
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
                Some(Obj::Closure(p, _)) => {
                    out.push_str("#<procedure ");
                    out.push_str(&p.name);
                    out.push('>');
                }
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
        Ok(Value::Cap(self.heap.add_cap(id)?))
    }

    /// Adds a capability and names it in the map the package's chunks
    /// receive as `caps`.
    pub(crate) fn add_named_cap(&mut self, name: &str, id: CapId) -> Result<Value, Error> {
        let key = Key::Sym(self.heap.intern(name)?);
        self.ensure(key.bytes()).map_err(fatal)?;
        let cap = self.add_cap(id)?;
        if let Value::Obj(h) = self.caps {
            self.heap.map_set(h, key, cap)?;
        }
        Ok(cap)
    }
}

/// Where `Machine::write` writes: a plain string for messages, or
/// charged text for `repr`.
trait Sink {
    fn push_str(&mut self, s: &str);
    fn push(&mut self, c: char);
    fn len(&self) -> usize;
}

impl Sink for String {
    fn push_str(&mut self, s: &str) {
        String::push_str(self, s)
    }
    fn push(&mut self, c: char) {
        String::push(self, c)
    }
    fn len(&self) -> usize {
        String::len(self)
    }
}

/// Charged text that stops taking more once the budget refuses it.
struct Charged<'a> {
    text: &'a mut Text,
    full: bool,
}

impl Sink for Charged<'_> {
    fn push_str(&mut self, s: &str) {
        if !self.full && self.text.push_str(s).is_err() {
            self.full = true;
        }
    }
    fn push(&mut self, c: char) {
        if !self.full && self.text.push(c).is_err() {
            self.full = true;
        }
    }
    fn len(&self) -> usize {
        self.text.as_str().len()
    }
}

pub(crate) fn fatal(f: Fault) -> Error {
    match f {
        Fault::Fatal(e) => e,
        Fault::Error(m) => Error::Raised(m),
        Fault::Raise(_) => Error::Raised("a value was raised".into()),
    }
}
