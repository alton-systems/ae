// SPDX-License-Identifier: MPL-2.0

//! The machine: one engine's state and its run loop.
//!
//! The call stack is a `Vec` of frames, not Rust's stack, so:
//!
//! - a tail call replaces the current frame, and deep recursion costs
//!   memory, which is charged to the package's budget like any other;
//! - a function's variables live in its window of the value stack, as
//!   in Lua 5.0, so a call allocates nothing on the heap. A variable a
//!   closure captures gets an upvalue, open on its slot while the
//!   function runs and closed (the value moved into it) when the
//!   function returns, tail-calls or is unwound;
//! - the loop burns one unit of fuel per instruction. It settles the
//!   count, checks the interrupt flag (which nothing in the language
//!   can clear) and lets the collector run once every [`BATCH`]
//!   instructions: an interrupt lands within that many instructions
//!   (plus whatever builtin is running), and can't be caught;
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
use crate::compile::{CErr, Capture, Compiler, Mode, Op, Slots, Specials};
use crate::error::Error;
use crate::expand::Rules;
use crate::heap::{
    Buf, CAP_BYTES, Code, FRAME_BYTES, Frames, HEADER, Heap, OutOfMemory, SLOT, Text, datum_bytes,
};
use crate::host::{CapId, Host};
use crate::reader::{Datum, ReadError, Sym, read_all};
use crate::value::{Handle, Key, Obj, Upval, Value};

/// How many instructions run between two checks of the fuel, the
/// interrupt and the collector. The idea is piccolo's
/// (`Executor::VM_GRANULARITY`, 64), which runs a batch of instructions
/// and then charges fuel for them. The compiler only emits forward
/// jumps, so every loop goes through a call; a batch bounds the time
/// between checks however long a function's straight-line code is.
pub(crate) const BATCH: u32 = 64;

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

/// One call: the function, where it is, and its window: slot `i` of
/// the function is `stack[base + i]`, and the closure itself sits just
/// below, at `stack[base - 1]`.
struct Frame {
    proto: Code,
    pc: usize,
    base: usize,
    closure: Handle,
}

struct TryRec {
    frames: usize,
    stack: usize,
    handler: Value,
    resume: usize,
}

/// Room reserved on the value stack past a function's window when it
/// is called, collecting first if it must, for its temporaries.
const STACK_SLACK: usize = 32;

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
    /// The open upvalues, by the stack slot they point to, ascending.
    open: Buf<(u32, Handle)>,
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
            open: heap.buf(),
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
        let f = Value::Obj(self.heap.closure(code, &[])?);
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
            .chain(self.frames.iter().map(|f| Value::Obj(f.closure)))
            .chain(self.open.iter().map(|(_, h)| Value::Obj(*h)))
            .chain(self.tries.iter().map(|t| t.handler));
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
        // A closure made during the call may have escaped into the
        // state or the globals: its variables leave the stack first.
        self.close_upvals(0);
        self.stack.clear();
        self.stack.shrink(1024);
        self.frames.truncate(&mut self.heap, 0);
        self.tries.clear();
        self.tries.shrink(64);
    }

    fn drive(&mut self, argc: usize) -> Result<Value, Error> {
        let mut step = self.call(argc, false).map(drop);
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
            self.close_upvals(rec.stack);
            self.stack.truncate(rec.stack);
            let Some(top) = self.frames.last_mut() else {
                return Err(Error::Internal("a try without its frame".into()));
            };
            top.pc = rec.resume;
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
                Ok(_) => return Ok(()),
                Err(f) => fault = f,
            }
        }
    }

    fn pop(&mut self) -> Value {
        self.stack.pop().unwrap_or(Value::Unspecified)
    }

    /// Runs until the outermost frame returns or a fault, then charges
    /// the fuel the last, unfinished batch used.
    fn run(&mut self) -> Result<(), Fault> {
        let batch = self.batch();
        let mut left = batch;
        let result = self.run_batches(batch, &mut left);
        self.fuel = self.fuel.saturating_sub(u64::from(batch - left));
        result
    }

    /// Instructions per batch: one under the collector's stress test,
    /// which collects at every instruction that allocated.
    fn batch(&self) -> u32 {
        if self.heap.stress { 1 } else { BATCH }
    }

    /// The check between batches: the fuel the batch used, the
    /// interrupt, and a collection if one is due.
    fn checkpoint(&mut self, ran: u32) -> Result<(), Fault> {
        self.burn(u64::from(ran))?;
        if self.stop.load(Ordering::Relaxed) {
            return Err(Fault::Fatal(Error::Interrupted));
        }
        if self.heap.wants_gc() {
            self.collect();
        }
        Ok(())
    }

    /// The interpreter loop. The current frame's code, position and
    /// window are kept in locals, and read again from the frame only
    /// when a call, a return or an unwind changes the frame; its
    /// position is written back before each call, as the place to
    /// return to.
    fn run_batches(&mut self, batch: u32, left: &mut u32) -> Result<(), Fault> {
        'frames: loop {
            let Some(frame) = self.frames.last() else {
                return Ok(());
            };
            let code = frame.proto.clone();
            let (mut pc, base, closure) = (frame.pc, frame.base, frame.closure);
            loop {
                if *left == 0 {
                    self.checkpoint(batch)?;
                    *left = batch;
                }
                *left -= 1;
                let Some(&op) = code.code.get(pc) else {
                    return Err(Fault::internal("ran past the end of a function"));
                };
                pc += 1;
                match op {
                    Op::Const(i) => {
                        let v = code.consts[i as usize];
                        self.stack.push(v)?;
                    }
                    Op::Quote(i) => {
                        let d = code.quotes[i as usize].clone();
                        let v = self.materialize(&d)?;
                        self.stack.push(v)?;
                    }
                    Op::Local(i) => {
                        let v = self.local(base, i)?;
                        self.stack.push(v)?;
                    }
                    Op::SetLocal(i) => {
                        let v = self.pop();
                        match self.stack.get_mut(base + i as usize) {
                            Some(slot) => *slot = v,
                            None => return Err(Fault::internal("no such local")),
                        }
                    }
                    Op::Upval(k) => {
                        let v = self.upval_get(closure, k)?;
                        self.stack.push(v)?;
                    }
                    Op::SetUpval(k) => {
                        let v = self.pop();
                        self.upval_set(closure, k, v)?;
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
                    Op::Jump(t) => pc = t as usize,
                    Op::JumpIfFalse(t) => {
                        if self.pop() == Value::Bool(false) {
                            pc = t as usize;
                        }
                    }
                    Op::JumpIfFalseElsePop(t) => {
                        if self.stack.last() == Some(&Value::Bool(false)) {
                            pc = t as usize;
                        } else {
                            self.stack.pop();
                        }
                    }
                    Op::JumpIfTrueElsePop(t) => {
                        if self.stack.last() != Some(&Value::Bool(false)) {
                            pc = t as usize;
                        } else {
                            self.stack.pop();
                        }
                    }
                    Op::Closure(i) => {
                        let p = code
                            .inner(i as usize)
                            .ok_or_else(|| Fault::internal("no such function"))?;
                        self.make_closure(p, base, closure)?;
                    }
                    Op::Call(n) => {
                        self.save_pc(pc);
                        if self.call(n as usize, false)? {
                            continue 'frames;
                        }
                    }
                    Op::TailCall(n) => {
                        self.save_pc(pc);
                        if self.call(n as usize, true)? {
                            continue 'frames;
                        }
                    }
                    Op::Return => {
                        self.ret()?;
                        continue 'frames;
                    }
                    Op::Pop => {
                        self.stack.pop();
                    }
                    Op::TryStart(resume) => {
                        let handler = self.pop();
                        self.tries.push(TryRec {
                            frames: self.frames.len(),
                            stack: self.stack.len(),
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
                            if tail {
                                self.ret()?;
                                continue 'frames;
                            }
                        } else {
                            let f = self.global(slot)?;
                            self.stack.insert(n - 2, f)?;
                            self.save_pc(pc);
                            if self.call(2, tail)? {
                                continue 'frames;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Writes the current frame's position back: where it resumes.
    fn save_pc(&mut self, pc: usize) {
        if let Some(f) = self.frames.last_mut() {
            f.pc = pc;
        }
    }

    fn ret(&mut self) -> Result<(), Fault> {
        let v = self.pop();
        if let Some(f) = self.frames.pop(&mut self.heap) {
            self.close_upvals(f.base);
            self.stack.truncate(f.base - 1);
        }
        Ok(self.stack.push(v)?)
    }

    /// Calls the procedure below `argc` arguments on the stack. In tail
    /// position the callee replaces the current frame. The arguments
    /// become the first slots of the callee's window, where they are.
    /// Whether the frame on top changed: not for a builtin that
    /// returned its value in place.
    fn call(&mut self, argc: usize, tail: bool) -> Result<bool, Fault> {
        let fpos = self.stack.len() - argc - 1;
        let f = self.stack[fpos];
        let (proto, closure) = match f {
            Value::Builtin(id) => return self.call_builtin(id, fpos, tail),
            Value::Obj(h) => match self.heap.get(h) {
                Some(Obj::Closure(p, _)) => (p.clone(), h),
                _ => return Err(Fault::Error(format!("not a procedure: {}", self.brief(f)))),
            },
            _ => return Err(Fault::Error(format!("not a procedure: {}", self.brief(f)))),
        };
        let nparams = proto.nparams;
        if argc < nparams || (!proto.rest && argc > nparams) {
            return Err(Fault::Error(format!(
                "{}: expected {}{} argument(s), got {argc}",
                proto.name,
                if proto.rest { "at least " } else { "" },
                nparams
            )));
        }
        let extra = argc - nparams;
        let frame_bytes = if tail { 0 } else { FRAME_BYTES };
        let rest_bytes = if proto.rest { HEADER * extra } else { 0 };
        self.ensure(rest_bytes + frame_bytes)?;
        self.reserve_stack(proto.frame_size + STACK_SLACK)?;
        let mut rest = Value::Nil;
        if proto.rest {
            for i in (0..extra).rev() {
                let car = self.stack[fpos + 1 + nparams + i];
                rest = Value::Obj(self.heap.pair(car, rest)?);
            }
        }
        let mut at = fpos;
        if tail && let Some(top) = self.frames.last() {
            // The callee and its arguments move down over the caller.
            let caller = top.base;
            self.close_upvals(caller);
            at = caller - 1;
            self.stack.copy_within(fpos..fpos + 1 + nparams, at);
        }
        self.stack.truncate(at + 1 + nparams);
        if proto.rest {
            self.stack.push(rest)?;
        }
        let window = proto.frame_size;
        self.stack.resize(at + 1 + window, Value::Unspecified)?;
        let frame = Frame {
            proto,
            pc: 0,
            base: at + 1,
            closure,
        };
        match self.frames.last_mut() {
            Some(top) if tail => *top = frame,
            _ => self.frames.push(&mut self.heap, frame)?,
        }
        Ok(true)
    }

    /// Makes room on the value stack for `more` values, collecting
    /// first if the budget is short.
    fn reserve_stack(&mut self, more: usize) -> Result<(), Fault> {
        if self.stack.reserve(more).is_ok() {
            return Ok(());
        }
        self.collect();
        Ok(self.stack.reserve(more)?)
    }

    /// A closure of `p`, made in the frame whose window starts at `base`
    /// and whose closure is `closure`. Pushed on the stack.
    fn make_closure(&mut self, p: Code, base: usize, closure: Handle) -> Result<(), Fault> {
        let n = p.captures.len();
        // The closure, and an upvalue for each capture at most.
        self.ensure(HEADER * (n + 1) + SLOT * n)?;
        let mut upvals = self.heap.buf();
        upvals.reserve(n)?;
        for cap in p.captures.iter() {
            let h = match *cap {
                Capture::Local(slot) => self.open_upval(base + slot as usize)?,
                Capture::Upval(k) => self.closure_upval(closure, k)?,
            };
            upvals.push(h)?;
        }
        let h = self.heap.closure(p, &upvals)?;
        Ok(self.stack.push(Value::Obj(h))?)
    }

    /// The open upvalue on stack slot `index`, made if there is none:
    /// every closure that captures one variable shares its upvalue.
    fn open_upval(&mut self, index: usize) -> Result<Handle, Fault> {
        let index = u32::try_from(index).map_err(|_| Fault::internal("stack index"))?;
        match self.open.binary_search_by_key(&index, |(i, _)| *i) {
            Ok(at) => Ok(self.open[at].1),
            Err(at) => {
                let h = self.heap.upval(index)?;
                self.open.insert(at, (index, h))?;
                Ok(h)
            }
        }
    }

    /// Closes every open upvalue on a stack slot from `from` up: the
    /// value moves from the stack into the upvalue.
    fn close_upvals(&mut self, from: usize) {
        while let Some(&(index, h)) = self.open.last() {
            if (index as usize) < from {
                break;
            }
            let v = self
                .stack
                .get(index as usize)
                .copied()
                .unwrap_or(Value::Unspecified);
            self.heap.set_upval(h, Upval::Closed(v));
            self.open.pop();
        }
    }

    fn closure_upval(&self, closure: Handle, k: u16) -> Result<Handle, Fault> {
        match self.heap.get(closure) {
            Some(Obj::Closure(_, upvals)) => upvals
                .get(k as usize)
                .copied()
                .ok_or_else(|| Fault::internal("no such upvalue")),
            _ => Err(Fault::internal("not a closure")),
        }
    }

    fn upval_get(&self, closure: Handle, k: u16) -> Result<Value, Fault> {
        let h = self.closure_upval(closure, k)?;
        match self.heap.get(h) {
            Some(Obj::Upval(Upval::Open(i))) => self
                .stack
                .get(*i as usize)
                .copied()
                .ok_or_else(|| Fault::internal("open upvalue past the stack")),
            Some(Obj::Upval(Upval::Closed(v))) => Ok(*v),
            _ => Err(Fault::internal("not an upvalue")),
        }
    }

    fn upval_set(&mut self, closure: Handle, k: u16, v: Value) -> Result<(), Fault> {
        let h = self.closure_upval(closure, k)?;
        match self.heap.get(h) {
            Some(Obj::Upval(Upval::Open(i))) => match self.stack.get_mut(*i as usize) {
                Some(slot) => *slot = v,
                None => return Err(Fault::internal("open upvalue past the stack")),
            },
            Some(Obj::Upval(Upval::Closed(_))) => {
                self.heap.set_upval(h, Upval::Closed(v));
            }
            _ => return Err(Fault::internal("not an upvalue")),
        }
        Ok(())
    }

    fn call_builtin(&mut self, id: u16, fpos: usize, tail: bool) -> Result<bool, Fault> {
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
                    return Ok(true);
                }
                Ok(false)
            }
            Action::Call(g, gargs) => {
                self.stack.truncate(fpos);
                self.stack.push(g)?;
                self.stack.extend_from_slice(&gargs)?;
                self.call(gargs.len(), tail)
            }
        }
    }

    fn local(&self, base: usize, i: u16) -> Result<Value, Fault> {
        self.stack
            .get(base + i as usize)
            .copied()
            .ok_or_else(|| Fault::internal("no such local"))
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
                Some(Obj::Upval(_)) => out.push_str("#<upvalue>"),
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
