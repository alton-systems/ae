//! The compiler: data to bytecode, after macro expansion.
//!
//! Variables are resolved here, once: a local becomes (frames up,
//! slot), a module global a slot number. Nothing at run time looks a
//! name up, and nothing at run time can see a frame it wasn't compiled
//! to see: there is no instruction that reaches a caller's frame, and
//! no builtin that reaches an environment.
//!
//! Tail position is tracked, and a call in tail position becomes
//! `TailCall`, which replaces the caller's frame: every tail call is
//! proper, mutual ones included.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;

use crate::expand::{Budget, Rules};
use crate::heap::{Buf, Charge, Heap, OutOfMemory};
use crate::reader::{Datum, MAX_DEPTH, Sym, make_list};
use crate::value::Value;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Op {
    Const(u32),
    /// Builds a fresh copy of a quoted datum (or a string literal).
    Quote(u32),
    Local(u16, u16),
    SetLocal(u16, u16),
    /// A module global, or else the base library's.
    Global(u32),
    /// The base library's only (isolated code and the prelude).
    Base(u32),
    DefGlobal(u32),
    Jump(u32),
    JumpIfFalse(u32),
    JumpIfFalseElsePop(u32),
    JumpIfTrueElsePop(u32),
    Closure(u32),
    Call(u16),
    TailCall(u16),
    Return,
    Pop,
    /// A new frame of `.1` slots, the first `.0` taken from the stack.
    PushEnv(u16, u16),
    PopEnv,
    /// Pops a handler; until `TryEnd`, an error resumes at `.0` with
    /// the handler's result.
    TryStart(u32),
    TryEnd,
    /// `(op a b)` where `op` names a base arithmetic or comparison
    /// procedure: the global at slot `.1`, run inline when it is still
    /// the base's and both arguments are integers in range, and called
    /// like any procedure otherwise (`.2`: in tail position).
    Prim(Prim, u32, bool),
}

/// The procedures `Op::Prim` runs inline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Prim {
    Add,
    Sub,
    Mul,
    Eq,
    Lt,
    Gt,
    Le,
    Ge,
    Quotient,
    Remainder,
}

impl Prim {
    fn of(name: &str) -> Option<Prim> {
        Some(match name {
            "+" => Prim::Add,
            "-" => Prim::Sub,
            "*" => Prim::Mul,
            "=" => Prim::Eq,
            "<" => Prim::Lt,
            ">" => Prim::Gt,
            "<=" => Prim::Le,
            ">=" => Prim::Ge,
            "quotient" => Prim::Quotient,
            "remainder" => Prim::Remainder,
            _ => return None,
        })
    }

    /// The result, or `None` where the procedure itself must answer
    /// (an overflow, a division by zero), with its own error.
    pub(crate) fn apply(self, a: i64, b: i64) -> Option<Value> {
        Some(match self {
            Prim::Add => Value::Int(a.checked_add(b)?),
            Prim::Sub => Value::Int(a.checked_sub(b)?),
            Prim::Mul => Value::Int(a.checked_mul(b)?),
            Prim::Eq => Value::Bool(a == b),
            Prim::Lt => Value::Bool(a < b),
            Prim::Gt => Value::Bool(a > b),
            Prim::Le => Value::Bool(a <= b),
            Prim::Ge => Value::Bool(a >= b),
            Prim::Quotient => Value::Int(a.checked_div(b)?),
            Prim::Remainder => Value::Int(a.checked_rem(b)?),
        })
    }
}

/// A compiled function. Every part of it is charged while it lives:
/// the buffers as they were filled, its own record and name by
/// `charge`, which only the heap makes.
pub(crate) struct Proto {
    pub(crate) name: Rc<str>,
    pub(crate) nparams: usize,
    pub(crate) rest: bool,
    pub(crate) frame_size: usize,
    pub(crate) code: Buf<Op>,
    pub(crate) consts: Buf<Value>,
    pub(crate) quotes: Buf<Datum>,
    pub(crate) protos: Buf<Rc<Proto>>,
    _charge: Charge,
}

pub(crate) enum CErr {
    Msg(String),
    Fuel,
    Interrupted,
    /// A symbol didn't fit in the budget.
    Memory,
}

impl From<OutOfMemory> for CErr {
    fn from(_: OutOfMemory) -> CErr {
        CErr::Memory
    }
}

fn msg(text: impl Into<String>) -> CErr {
    CErr::Msg(text.into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// A package's chunk: top-level `define` and `define-syntax` make
    /// module globals and macros.
    Module,
    /// The base library itself.
    Prelude,
    /// `eval-in`: only its parameters and the base library are
    /// visible, and its `define`s are local.
    Isolated,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Special {
    Quote,
    If,
    Define,
    Set,
    Lambda,
    Let,
    LetStar,
    Letrec,
    Begin,
    Cond,
    And,
    Or,
    When,
    Unless,
    DefineSyntax,
    Try,
}

pub(crate) struct Specials {
    table: HashMap<Sym, Special>,
    pub(crate) else_: Sym,
    pub(crate) ellipsis: Sym,
    pub(crate) underscore: Sym,
    pub(crate) syntax_rules: Sym,
}

impl Specials {
    pub(crate) fn new(heap: &mut Heap) -> Result<Specials, OutOfMemory> {
        use Special::*;
        let table = [
            ("quote", Quote),
            ("if", If),
            ("define", Define),
            ("set!", Set),
            ("lambda", Lambda),
            ("let", Let),
            ("let*", LetStar),
            ("letrec", Letrec),
            ("letrec*", Letrec),
            ("begin", Begin),
            ("cond", Cond),
            ("and", And),
            ("or", Or),
            ("when", When),
            ("unless", Unless),
            ("define-syntax", DefineSyntax),
            ("try", Try),
        ]
        .into_iter()
        .map(|(name, k)| Ok((heap.intern(name)?, k)))
        .collect::<Result<_, OutOfMemory>>()?;
        Ok(Specials {
            table,
            else_: heap.intern("else")?,
            ellipsis: heap.intern("...")?,
            underscore: heap.intern("_")?,
            syntax_rules: heap.intern("syntax-rules")?,
        })
    }

    fn reserved(&self, s: Sym) -> bool {
        self.table.contains_key(&s)
            || [
                self.else_,
                self.ellipsis,
                self.underscore,
                self.syntax_rules,
            ]
            .contains(&s)
    }
}

/// Global slots: one per name, for the engine's life.
#[derive(Default)]
pub(crate) struct Slots {
    by_sym: HashMap<Sym, u32>,
    pub(crate) names: Vec<Sym>,
}

impl Slots {
    pub(crate) fn get(&self, s: Sym) -> Option<u32> {
        self.by_sym.get(&s).copied()
    }

    pub(crate) fn get_or_add(&mut self, s: Sym) -> u32 {
        if let Some(&slot) = self.by_sym.get(&s) {
            return slot;
        }
        let slot = self.names.len() as u32;
        self.names.push(s);
        self.by_sym.insert(s, slot);
        slot
    }
}

enum Head {
    Special(Special),
    Macro(Rc<Rules>),
    Call,
}

/// What one function compiles to, so far: charged as it grows.
struct Emit {
    code: Buf<Op>,
    consts: Buf<Value>,
    quotes: Buf<Datum>,
    protos: Buf<Rc<Proto>>,
}

impl Emit {
    fn new(heap: &Heap) -> Emit {
        Emit {
            code: heap.buf(),
            consts: heap.buf(),
            quotes: heap.buf(),
            protos: heap.buf(),
        }
    }

    fn op(&mut self, op: Op) -> CResult {
        Ok(self.code.push(op)?)
    }

    fn konst(&mut self, v: Value) -> CResult {
        self.consts.push(v)?;
        self.op(Op::Const(self.consts.len() as u32 - 1))
    }

    fn here(&self) -> u32 {
        self.code.len() as u32
    }

    /// Emits a jump to be patched; returns where it is.
    fn jump(&mut self, op: Op) -> CResult<usize> {
        self.op(op)?;
        Ok(self.code.len() - 1)
    }

    fn patch(&mut self, at: usize, target: u32) {
        self.code[at] = match self.code[at] {
            Op::Jump(_) => Op::Jump(target),
            Op::JumpIfFalse(_) => Op::JumpIfFalse(target),
            Op::JumpIfFalseElsePop(_) => Op::JumpIfFalseElsePop(target),
            Op::JumpIfTrueElsePop(_) => Op::JumpIfTrueElsePop(target),
            Op::TryStart(_) => Op::TryStart(target),
            other => other,
        };
    }

    fn closure(&mut self, p: Rc<Proto>) -> CResult {
        self.protos.push(p)?;
        self.op(Op::Closure(self.protos.len() as u32 - 1))
    }
}

pub(crate) struct Compiler<'m> {
    heap: &'m mut Heap,
    slots: &'m mut Slots,
    macros: &'m mut HashMap<Sym, Rc<Rules>>,
    base: &'m [Option<Value>],
    sp: &'m Specials,
    mode: Mode,
    fuel: &'m mut u64,
    stop: &'m AtomicBool,
    scopes: Vec<Vec<Sym>>,
    depth: usize,
}

type CResult<T = ()> = Result<T, CErr>;

impl<'m> Compiler<'m> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        heap: &'m mut Heap,
        slots: &'m mut Slots,
        macros: &'m mut HashMap<Sym, Rc<Rules>>,
        base: &'m [Option<Value>],
        sp: &'m Specials,
        mode: Mode,
        fuel: &'m mut u64,
        stop: &'m AtomicBool,
    ) -> Self {
        Compiler {
            heap,
            slots,
            macros,
            base,
            sp,
            mode,
            fuel,
            stop,
            scopes: Vec::new(),
            depth: 0,
        }
    }

    /// Compiles a chunk: the body of a function of `params`.
    pub(crate) fn chunk(&mut self, params: &[Sym], forms: &[Datum]) -> CResult<Rc<Proto>> {
        let top = self.mode != Mode::Isolated;
        self.function("chunk".into(), params, None, forms, top)
    }

    fn budget(&mut self) -> Budget<'_> {
        Budget {
            fuel: &mut *self.fuel,
            stop: self.stop,
        }
    }

    fn function(
        &mut self,
        name: Rc<str>,
        params: &[Sym],
        rest: Option<Sym>,
        body: &[Datum],
        top: bool,
    ) -> CResult<Rc<Proto>> {
        let mut vars = params.to_vec();
        vars.extend(rest);
        self.scopes.push(vars);
        let emitted = self.function_body(body, top);
        let vars = self.scopes.pop().unwrap_or_default();
        let e = emitted?;
        if vars.len() > u16::MAX as usize {
            return Err(msg("too many variables in one function"));
        }
        let charge = self.heap.function_charge(&name)?;
        Ok(Rc::new(Proto {
            _charge: charge,
            name,
            nparams: params.len(),
            rest: rest.is_some(),
            frame_size: vars.len(),
            code: e.code,
            consts: e.consts,
            quotes: e.quotes,
            protos: e.protos,
        }))
    }

    fn function_body(&mut self, body: &[Datum], top: bool) -> CResult<Emit> {
        if !top {
            let defines = self.scan_defines(body)?;
            if let Some(scope) = self.scopes.last_mut() {
                scope.extend(defines);
            }
        }
        let mut e = Emit::new(self.heap);
        self.body(body, true, top, &mut e)?;
        e.op(Op::Return)?;
        Ok(e)
    }

    /// The names a body defines with internal `define`s (and inside
    /// `begin`), which become slots of the body's frame.
    fn scan_defines(&mut self, body: &[Datum]) -> CResult<Vec<Sym>> {
        let mut out = Vec::new();
        for form in body {
            self.scan_one(form, &mut out)?;
        }
        Ok(out)
    }

    fn scan_one(&mut self, form: &Datum, out: &mut Vec<Sym>) -> CResult {
        let Datum::List(items, None) = form else {
            return Ok(());
        };
        match self.head(&items[0]) {
            Head::Special(Special::Define) => out.push(define_name(items)?),
            Head::Special(Special::Begin) => {
                for x in &items[1..] {
                    self.scan_one(x, out)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn body(&mut self, forms: &[Datum], tail: bool, top: bool, e: &mut Emit) -> CResult {
        if forms.is_empty() {
            e.konst(Value::Unspecified)?;
            return Ok(());
        }
        for (i, form) in forms.iter().enumerate() {
            let last = i + 1 == forms.len();
            self.expr(form, tail && last, top, e)?;
            if !last {
                e.op(Op::Pop)?;
            }
        }
        Ok(())
    }

    fn expr(&mut self, d: &Datum, tail: bool, top: bool, e: &mut Emit) -> CResult {
        self.budget().burn(1)?;
        if self.depth >= MAX_DEPTH {
            return Err(msg(format!("expression nested more than {MAX_DEPTH} deep")));
        }
        self.depth += 1;
        let r = self.expr_inner(d, tail, top, e);
        self.depth -= 1;
        r
    }

    fn expr_inner(&mut self, d: &Datum, tail: bool, top: bool, e: &mut Emit) -> CResult {
        match d {
            Datum::Int(n) => e.konst(Value::Int(*n))?,
            Datum::Bool(b) => e.konst(Value::Bool(*b))?,
            Datum::Str(_) | Datum::Vector(_) => self.quote(d, e)?,
            Datum::Nil => return Err(msg("() is not an expression; write '()")),
            Datum::Sym(s) => self.variable(*s, e)?,
            Datum::List(_, Some(_)) => return Err(msg("a dotted list is not an expression")),
            Datum::List(items, None) => match self.head(&items[0]) {
                Head::Special(k) => self.special(k, items, tail, top, e)?,
                Head::Macro(rules) => {
                    let mut budget = Budget {
                        fuel: &mut *self.fuel,
                        stop: self.stop,
                    };
                    let out = rules.expand(d, &mut *self.heap, &mut budget)?;
                    self.expr(&out, tail, top, e)?;
                }
                Head::Call => self.call(items, tail, e)?,
            },
        }
        Ok(())
    }

    fn quote(&mut self, d: &Datum, e: &mut Emit) -> CResult {
        match d {
            Datum::Nil => e.konst(Value::Nil),
            Datum::Bool(b) => e.konst(Value::Bool(*b)),
            Datum::Int(n) => e.konst(Value::Int(*n)),
            Datum::Sym(s) => e.konst(Value::Sym(self.heap.root(*s))),
            _ => {
                e.quotes.push(d.clone())?;
                e.op(Op::Quote(e.quotes.len() as u32 - 1))
            }
        }
    }

    fn local(&self, s: Sym) -> Option<(u16, u16)> {
        for (d, scope) in self.scopes.iter().rev().enumerate() {
            if let Some(i) = scope.iter().rposition(|v| *v == s) {
                return Some((d as u16, i as u16));
            }
        }
        None
    }

    fn head(&self, d: &Datum) -> Head {
        let Datum::Sym(s) = d else {
            return Head::Call;
        };
        if self.local(*s).is_some() {
            return Head::Call;
        }
        let g = self.heap.root(*s);
        if let Some(k) = self.sp.table.get(&g) {
            return Head::Special(*k);
        }
        if let Some(rules) = self.macros.get(&g) {
            return Head::Macro(rules.clone());
        }
        Head::Call
    }

    fn variable(&mut self, s: Sym, e: &mut Emit) -> CResult {
        if let Some((d, i)) = self.local(s) {
            e.op(Op::Local(d, i))?;
            return Ok(());
        }
        // An alias not bound by its own expansion means what its
        // original means where the macro was defined: a chunk's
        // parameters (`caps`, `state`, the same in every chunk of a
        // package), or else the module's level. The locals in between
        // are the user's, and can't capture it.
        let g = self.heap.root(s);
        if g != s
            && self.mode == Mode::Module
            && let Some(i) = self
                .scopes
                .first()
                .and_then(|chunk| chunk.iter().position(|v| *v == g))
        {
            e.op(Op::Local((self.scopes.len() - 1) as u16, i as u16))?;
            return Ok(());
        }
        if self.sp.reserved(g) || self.macros.contains_key(&g) {
            return Err(msg(format!("{} is syntax, not a value", self.heap.name(g))));
        }
        match self.mode {
            Mode::Module => e.op(Op::Global(self.slots.get_or_add(g)))?,
            Mode::Prelude => e.op(Op::Base(self.slots.get_or_add(g)))?,
            Mode::Isolated => match self.slots.get(g) {
                Some(slot) if matches!(self.base.get(slot as usize), Some(Some(_))) => {
                    e.op(Op::Base(slot))?
                }
                _ => {
                    return Err(msg(format!("unbound variable: {}", self.heap.name(g))));
                }
            },
        }
        Ok(())
    }

    fn special(
        &mut self,
        k: Special,
        items: &[Datum],
        tail: bool,
        top: bool,
        e: &mut Emit,
    ) -> CResult {
        let args = &items[1..];
        match k {
            Special::Quote => {
                if args.len() != 1 {
                    return Err(msg("quote takes one datum"));
                }
                self.quote(&args[0], e)?;
            }
            Special::If => {
                if !(2..=3).contains(&args.len()) {
                    return Err(msg(
                        "if takes a test, a consequent and maybe an alternative",
                    ));
                }
                self.expr(&args[0], false, false, e)?;
                let jf = e.jump(Op::JumpIfFalse(0))?;
                self.expr(&args[1], tail, false, e)?;
                let j = e.jump(Op::Jump(0))?;
                e.patch(jf, e.here());
                match args.get(2) {
                    Some(alt) => self.expr(alt, tail, false, e)?,
                    None => e.konst(Value::Unspecified)?,
                }
                e.patch(j, e.here());
            }
            Special::Define => self.define(args, top, e)?,
            Special::Set => {
                let [Datum::Sym(s), value] = args else {
                    return Err(msg("set! takes a variable and a value"));
                };
                let Some((d, i)) = self.local(*s) else {
                    return Err(msg(format!(
                        "can't set! {}: a module's globals are immutable once it is loaded; \
                         the host loads a new version",
                        self.heap.name(self.heap.root(*s))
                    )));
                };
                self.expr(value, false, false, e)?;
                e.op(Op::SetLocal(d, i))?;
                e.konst(Value::Unspecified)?;
            }
            Special::Lambda => {
                let Some(params) = args.first() else {
                    return Err(msg("lambda takes parameters and a body"));
                };
                let p = self.lambda(params, &args[1..], "lambda".into())?;
                e.closure(p)?;
            }
            Special::Let => self.let_(args, tail, e)?,
            Special::LetStar => {
                let Some(bindings) = args.first() else {
                    return Err(msg("let* takes bindings and a body"));
                };
                let (names, inits) = bindings_of(bindings)?;
                self.let_star(&names, &inits, &args[1..], tail, e)?;
            }
            Special::Letrec => self.letrec(args, tail, e)?,
            Special::Begin => self.body(args, tail, top, e)?,
            Special::Cond => self.cond(args, tail, e)?,
            Special::And | Special::Or => {
                if args.is_empty() {
                    e.konst(Value::Bool(k == Special::And))?;
                    return Ok(());
                }
                let mut ends = Vec::new();
                for (i, a) in args.iter().enumerate() {
                    let last = i + 1 == args.len();
                    self.expr(a, tail && last, false, e)?;
                    if !last {
                        ends.push(e.jump(if k == Special::And {
                            Op::JumpIfFalseElsePop(0)
                        } else {
                            Op::JumpIfTrueElsePop(0)
                        })?);
                    }
                }
                let end = e.here();
                ends.into_iter().for_each(|j| e.patch(j, end));
            }
            Special::When | Special::Unless => {
                let Some(test) = args.first() else {
                    return Err(msg("when and unless take a test and a body"));
                };
                self.expr(test, false, false, e)?;
                let jf = e.jump(Op::JumpIfFalse(0))?;
                if k == Special::When {
                    self.body(&args[1..], tail, false, e)?;
                } else {
                    e.konst(Value::Unspecified)?;
                }
                let j = e.jump(Op::Jump(0))?;
                e.patch(jf, e.here());
                if k == Special::When {
                    e.konst(Value::Unspecified)?;
                } else {
                    self.body(&args[1..], tail, false, e)?;
                }
                e.patch(j, e.here());
            }
            Special::DefineSyntax => self.define_syntax(args, top, e)?,
            Special::Try => {
                let [body, handler] = args else {
                    return Err(msg("try takes an expression and a handler"));
                };
                self.expr(handler, false, false, e)?;
                let start = e.jump(Op::TryStart(0))?;
                self.expr(body, false, false, e)?;
                e.op(Op::TryEnd)?;
                e.patch(start, e.here());
            }
        }
        Ok(())
    }

    fn define(&mut self, args: &[Datum], top: bool, e: &mut Emit) -> CResult {
        let name = define_name_args(args)?;
        let compile_value = |c: &mut Self, e: &mut Emit| -> CResult {
            match &args[0] {
                Datum::List(head, tail) => {
                    let mut items = c.heap.buf();
                    items.extend_from_slice(&head[1..])?;
                    let params = make_list(items, tail.as_deref().cloned().unwrap_or(Datum::Nil))?;
                    let label = c.heap.name_rc(c.heap.root(name));
                    let p = c.lambda(&params, &args[1..], label)?;
                    e.closure(p)?;
                }
                _ => match args {
                    [_] => e.konst(Value::Unspecified)?,
                    [_, value] => c.expr(value, false, false, e)?,
                    _ => return Err(msg("define takes a name and one value")),
                },
            }
            Ok(())
        };
        if top {
            let g = self.heap.root(name);
            if self.sp.reserved(g) {
                return Err(msg(format!(
                    "can't define {}: it is syntax",
                    self.heap.name(g)
                )));
            }
            compile_value(self, e)?;
            e.op(Op::DefGlobal(self.slots.get_or_add(g)))?;
        } else {
            let Some(i) = self
                .scopes
                .last()
                .and_then(|scope| scope.iter().rposition(|v| *v == name))
            else {
                return Err(msg("define is only allowed at the start of a body"));
            };
            compile_value(self, e)?;
            e.op(Op::SetLocal(0, i as u16))?;
            e.konst(Value::Unspecified)?;
        }
        Ok(())
    }

    fn lambda(&mut self, params: &Datum, body: &[Datum], name: Rc<str>) -> CResult<Rc<Proto>> {
        let (fixed, rest) = params_of(params)?;
        self.function(name, &fixed, rest, body, false)
    }

    fn let_(&mut self, args: &[Datum], tail: bool, e: &mut Emit) -> CResult {
        match args.first() {
            None => Err(msg("let takes bindings and a body")),
            Some(Datum::Sym(name)) => {
                let Some(bindings) = args.get(1) else {
                    return Err(msg("a named let takes bindings and a body"));
                };
                self.named_let(*name, bindings, &args[2..], tail, e)
            }
            Some(bindings) => {
                let (names, inits) = bindings_of(bindings)?;
                for init in &inits {
                    self.expr(init, false, false, e)?;
                }
                self.frame(names, &args[1..], tail, e)
            }
        }
    }

    /// A frame whose first `names.len()` slots are on the stack, then
    /// the body's own defines; then the body.
    fn frame(&mut self, names: Vec<Sym>, body: &[Datum], tail: bool, e: &mut Emit) -> CResult {
        let n = names.len();
        self.scopes.push(names);
        let r = (|| {
            let defines = self.scan_defines(body)?;
            let scope = self.scopes.last_mut().ok_or_else(|| msg("no scope"))?;
            scope.extend(defines);
            let size = scope.len();
            if size > u16::MAX as usize {
                return Err(msg("too many variables in one frame"));
            }
            e.op(Op::PushEnv(n as u16, size as u16))?;
            self.body(body, tail, false, e)
        })();
        self.scopes.pop();
        r?;
        if !tail {
            e.op(Op::PopEnv)?;
        }
        Ok(())
    }

    fn let_star(
        &mut self,
        names: &[Sym],
        inits: &[Datum],
        body: &[Datum],
        tail: bool,
        e: &mut Emit,
    ) -> CResult {
        if names.len() <= 1 {
            for init in inits {
                self.expr(init, false, false, e)?;
            }
            return self.frame(names.to_vec(), body, tail, e);
        }
        if self.depth >= MAX_DEPTH {
            return Err(msg("let* with too many bindings"));
        }
        self.expr(&inits[0], false, false, e)?;
        e.op(Op::PushEnv(1, 1))?;
        self.scopes.push(vec![names[0]]);
        self.depth += 1;
        let r = self.let_star(&names[1..], &inits[1..], body, tail, e);
        self.depth -= 1;
        self.scopes.pop();
        r?;
        if !tail {
            e.op(Op::PopEnv)?;
        }
        Ok(())
    }

    fn letrec(&mut self, args: &[Datum], tail: bool, e: &mut Emit) -> CResult {
        let Some(bindings) = args.first() else {
            return Err(msg("letrec takes bindings and a body"));
        };
        let (names, inits) = bindings_of(bindings)?;
        let body = &args[1..];
        self.scopes.push(names);
        let r = (|| {
            let defines = self.scan_defines(body)?;
            let scope = self.scopes.last_mut().ok_or_else(|| msg("no scope"))?;
            scope.extend(defines);
            e.op(Op::PushEnv(0, scope.len() as u16))?;
            for (i, init) in inits.iter().enumerate() {
                self.expr(init, false, false, e)?;
                e.op(Op::SetLocal(0, i as u16))?;
            }
            self.body(body, tail, false, e)
        })();
        self.scopes.pop();
        r?;
        if !tail {
            e.op(Op::PopEnv)?;
        }
        Ok(())
    }

    /// `(let loop ((v init) ...) body)`: the inits are evaluated
    /// outside, then held in hidden slots of a frame that also binds
    /// `loop`, then `loop` is called with them.
    fn named_let(
        &mut self,
        name: Sym,
        bindings: &Datum,
        body: &[Datum],
        tail: bool,
        e: &mut Emit,
    ) -> CResult {
        let (vars, inits) = bindings_of(bindings)?;
        let n = vars.len();
        for init in &inits {
            self.expr(init, false, false, e)?;
        }
        let mut scope: Vec<Sym> = (0..n)
            .map(|_| self.heap.alias(name))
            .collect::<Result<_, OutOfMemory>>()?;
        scope.push(name);
        self.scopes.push(scope);
        e.op(Op::PushEnv(n as u16, n as u16 + 1))?;
        let r: CResult = (|| {
            let label = self.heap.name_rc(self.heap.root(name));
            let p = self.function(label, &vars, None, body, false)?;
            e.closure(p)?;
            e.op(Op::SetLocal(0, n as u16))?;
            e.op(Op::Local(0, n as u16))?;
            for i in 0..n {
                e.op(Op::Local(0, i as u16))?;
            }
            e.op(if tail {
                Op::TailCall(n as u16)
            } else {
                Op::Call(n as u16)
            })?;
            Ok(())
        })();
        self.scopes.pop();
        r?;
        if !tail {
            e.op(Op::PopEnv)?;
        }
        Ok(())
    }

    fn cond(&mut self, clauses: &[Datum], tail: bool, e: &mut Emit) -> CResult {
        let mut ends = Vec::new();
        let mut has_else = false;
        for (ci, clause) in clauses.iter().enumerate() {
            let Datum::List(parts, None) = clause else {
                return Err(msg("cond: each clause is a list"));
            };
            if self.is_else(&parts[0]) {
                if ci + 1 != clauses.len() {
                    return Err(msg("cond: else must be the last clause"));
                }
                self.body(&parts[1..], tail, false, e)?;
                has_else = true;
                break;
            }
            self.expr(&parts[0], false, false, e)?;
            if parts.len() == 1 {
                ends.push(e.jump(Op::JumpIfTrueElsePop(0))?);
                continue;
            }
            let jf = e.jump(Op::JumpIfFalse(0))?;
            self.body(&parts[1..], tail, false, e)?;
            ends.push(e.jump(Op::Jump(0))?);
            e.patch(jf, e.here());
        }
        if !has_else {
            e.konst(Value::Unspecified)?;
        }
        let end = e.here();
        ends.into_iter().for_each(|j| e.patch(j, end));
        Ok(())
    }

    fn is_else(&self, d: &Datum) -> bool {
        matches!(d, Datum::Sym(s) if self.local(*s).is_none() && self.heap.root(*s) == self.sp.else_)
    }

    fn define_syntax(&mut self, args: &[Datum], top: bool, e: &mut Emit) -> CResult {
        if !top || self.mode != Mode::Module {
            return Err(msg("define-syntax is only allowed at a module's top level"));
        }
        let [Datum::Sym(name), Datum::List(spec, None)] = args else {
            return Err(msg("define-syntax takes a name and (syntax-rules ...)"));
        };
        if !matches!(&spec[0], Datum::Sym(s) if self.heap.root(*s) == self.sp.syntax_rules) {
            return Err(msg(
                "define-syntax takes (syntax-rules ...): macros are templates, \
                 and run no code when they expand",
            ));
        }
        let g = self.heap.root(*name);
        if self.sp.reserved(g) {
            return Err(msg(format!("can't redefine {}", self.heap.name(g))));
        }
        let rules = Rules::parse(spec, self.sp, self.heap)?;
        self.macros.insert(g, Rc::new(rules));
        e.konst(Value::Unspecified)?;
        Ok(())
    }

    fn call(&mut self, items: &[Datum], tail: bool, e: &mut Emit) -> CResult {
        let argc = items.len() - 1;
        if argc > u16::MAX as usize {
            return Err(msg("too many arguments"));
        }
        // A free name means the module's global, or else the base's: in
        // a module, a base operator gets the inline path, which checks
        // at run time that the module hasn't defined the name since.
        if argc == 2
            && self.mode == Mode::Module
            && let Datum::Sym(s) = &items[0]
            && self.local(*s).is_none()
            && let g = self.heap.root(*s)
            && let Some(p) = Prim::of(self.heap.name(g))
            && !self.scopes.first().is_some_and(|chunk| chunk.contains(&g))
        {
            let slot = self.slots.get_or_add(g);
            self.expr(&items[1], false, false, e)?;
            self.expr(&items[2], false, false, e)?;
            e.op(Op::Prim(p, slot, tail))?;
            return Ok(());
        }
        for item in items {
            self.expr(item, false, false, e)?;
        }
        e.op(if tail {
            Op::TailCall(argc as u16)
        } else {
            Op::Call(argc as u16)
        })?;
        Ok(())
    }
}

fn define_name(items: &[Datum]) -> CResult<Sym> {
    define_name_args(&items[1..])
}

fn define_name_args(args: &[Datum]) -> CResult<Sym> {
    match args.first() {
        Some(Datum::Sym(s)) => Ok(*s),
        Some(Datum::List(head, _)) => match &head[0] {
            Datum::Sym(s) => Ok(*s),
            _ => Err(msg("define: the name must be a symbol")),
        },
        _ => Err(msg("define takes a name")),
    }
}

fn params_of(params: &Datum) -> CResult<(Vec<Sym>, Option<Sym>)> {
    let sym = |d: &Datum| match d {
        Datum::Sym(s) => Ok(*s),
        _ => Err(msg("parameters are symbols")),
    };
    match params {
        Datum::Nil => Ok((Vec::new(), None)),
        Datum::Sym(s) => Ok((Vec::new(), Some(*s))),
        Datum::List(items, tail) => {
            let fixed = items.iter().map(sym).collect::<CResult<Vec<_>>>()?;
            let rest = tail.as_deref().map(sym).transpose()?;
            Ok((fixed, rest))
        }
        _ => Err(msg("parameters are a list of symbols")),
    }
}

fn bindings_of(d: &Datum) -> CResult<(Vec<Sym>, Vec<Datum>)> {
    let items: &[Datum] = match d {
        Datum::Nil => &[],
        Datum::List(items, None) => items,
        _ => return Err(msg("bindings are a list of (name value)")),
    };
    let mut names = Vec::new();
    let mut inits = Vec::new();
    for b in items {
        match b {
            Datum::List(parts, None) if parts.len() == 2 => match &parts[0] {
                Datum::Sym(s) => {
                    names.push(*s);
                    inits.push(parts[1].clone());
                }
                _ => return Err(msg("a binding's name is a symbol")),
            },
            _ => return Err(msg("each binding is (name value)")),
        }
    }
    Ok((names, inits))
}
