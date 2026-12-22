// SPDX-License-Identifier: MPL-2.0

//! The builtins: pure functions over values, plus the few that reach
//! the host, and only through a capability value.
//!
//! Rules every builtin keeps:
//!
//! - it burns fuel in proportion to its work, before doing it;
//! - its temporaries are working memory from the heap: a `Buf` for a
//!   list of anything, a `Text` for text, each charged as it grows.
//!   No plain `Vec` or `String` sized by the package's data; the types
//!   can't stop one being written here, so `tests/working_memory.rs`
//!   checks this file for them;
//! - it calls `ensure` before what it stores in the heap, which makes
//!   room by collecting if it must, and holds no new handle across an
//!   `ensure`. What it stores goes through the heap's gate, which
//!   charges it and refuses what doesn't fit, so an `ensure` that is too
//!   small is an error, never memory past the budget;
//! - it never calls back into the VM: a builtin that needs a call
//!   (`apply`, `eval-in`) returns `Action::Call` and the VM makes it.
//!
//! None gives access to an environment, a frame, a global table or
//! the host: there is nothing to climb with.

use std::collections::HashMap;
use std::fmt::Write;
use std::rc::Rc;

use crate::compile::Mode;
use crate::error::Error;
use crate::heap::{Buf, CAP_BYTES, HEADER, SLOT, SYM_BYTES, Text};
use crate::host::{CapId, LineAnswer, LineQuery, Reply, Request};
use crate::reader::{ReadError, read_all};
use crate::value::{Handle, Key, Obj, Value};
use crate::vm::{Fault, Machine};

pub(crate) enum Action {
    Value(Value),
    Call(Value, Buf<Value>),
}

type R = Result<Action, Fault>;

pub(crate) struct Builtin {
    pub(crate) name: &'static str,
    pub(crate) f: fn(&mut Machine, &[Value]) -> R,
}

macro_rules! builtins {
    ($($name:literal => $f:ident),* $(,)?) => {
        pub(crate) static BUILTINS: &[Builtin] = &[$(Builtin { name: $name, f: $f }),*];
    };
}

builtins! {
    "+" => add, "-" => sub, "*" => mul, "quotient" => quotient, "remainder" => remainder,
    "modulo" => modulo, "=" => num_eq, "<" => lt, ">" => gt, "<=" => le, ">=" => ge,
    "min" => min, "max" => max, "abs" => abs,
    "bit-and" => bit_and, "bit-or" => bit_or, "bit-xor" => bit_xor,
    "shift-left" => shift_left, "shift-right" => shift_right,
    "number?" => is_number, "integer?" => is_number, "null?" => is_null, "pair?" => is_pair,
    "list?" => is_list, "symbol?" => is_symbol, "string?" => is_string, "vector?" => is_vector,
    "map?" => is_map, "procedure?" => is_procedure, "boolean?" => is_boolean,
    "capability?" => is_capability, "not" => not, "eq?" => eq, "equal?" => equal,
    "cons" => cons, "car" => car, "cdr" => cdr, "list" => list, "length" => length,
    "reverse" => reverse, "append" => append, "list-ref" => list_ref,
    "list->vector" => list_to_vector, "vector->list" => vector_to_list,
    "make-vector" => make_vector, "vector" => vector, "vector-ref" => vector_ref,
    "vector-set!" => vector_set, "vector-length" => vector_length, "vector-fill!" => vector_fill,
    "string-length" => string_length, "string-ref" => string_ref, "substring" => substring,
    "string-append" => string_append, "string=?" => string_eq, "string<?" => string_lt,
    "number->string" => number_to_string, "string->number" => string_to_number,
    "symbol->string" => symbol_to_string, "string->symbol" => string_to_symbol,
    "codes->string" => codes_to_string, "repr" => repr,
    "make-map" => make_map, "map-ref" => map_ref, "map-set!" => map_set,
    "map-delete!" => map_delete, "map-has?" => map_has, "map-keys" => map_keys,
    "map-count" => map_count,
    "apply" => apply, "error" => error, "raise" => raise, "eval-in" => eval_in,
    "read-file" => read_file, "narrow" => narrow, "buffer-read" => buffer_read,
    "buffer-selections" => buffer_selections, "buffer-edit" => buffer_edit,
    "buffer-line-count" => buffer_line_count, "buffer-line-of" => buffer_line_of,
    "buffer-line" => buffer_line, "buffer-open" => buffer_open,
}

fn val(v: Value) -> R {
    Ok(Action::Value(v))
}

fn fail<T>(text: String) -> Result<T, Fault> {
    Err(Fault::Error(text))
}

fn want(args: &[Value], n: usize, who: &str) -> Result<(), Fault> {
    if args.len() == n {
        Ok(())
    } else {
        fail(format!(
            "{who}: expected {n} argument(s), got {}",
            args.len()
        ))
    }
}

fn want_at_least(args: &[Value], n: usize, who: &str) -> Result<(), Fault> {
    if args.len() >= n {
        Ok(())
    } else {
        fail(format!(
            "{who}: expected at least {n} argument(s), got {}",
            args.len()
        ))
    }
}

fn int(m: &Machine, v: Value, who: &str) -> Result<i64, Fault> {
    match v {
        Value::Int(n) => Ok(n),
        _ => fail(format!("{who}: expected an integer, got {}", m.brief(v))),
    }
}

fn index(m: &Machine, v: Value, len: usize, who: &str) -> Result<usize, Fault> {
    let i = int(m, v, who)?;
    if i < 0 || i as u64 >= len as u64 {
        return fail(format!("{who}: index {i} out of range for length {len}"));
    }
    Ok(i as usize)
}

fn overflow(who: &str) -> Fault {
    Fault::Error(format!("{who}: integer overflow"))
}

/// The pair `v`, or an error naming `who`.
fn pair(m: &Machine, v: Value, who: &str) -> Result<(Value, Value), Fault> {
    if let Value::Obj(h) = v
        && let Some(Obj::Pair(a, d)) = m.heap.get(h)
    {
        return Ok((*a, *d));
    }
    fail(format!("{who}: expected a pair, got {}", m.brief(v)))
}

/// The elements of a proper list, one fuel each.
fn list_items(m: &mut Machine, mut v: Value, who: &str) -> Result<Buf<Value>, Fault> {
    let mut out = m.heap.buf();
    loop {
        match v {
            Value::Nil => return Ok(out),
            Value::Obj(h) => match m.heap.get(h) {
                Some(Obj::Pair(a, d)) => {
                    let (a, d) = (*a, *d);
                    out.push(a)?;
                    v = d;
                }
                _ => return fail(format!("{who}: expected a list")),
            },
            _ => return fail(format!("{who}: expected a list")),
        }
        m.burn(1)?;
    }
}

/// A list of `items`. The caller has made room for it.
fn make_list(m: &mut Machine, items: &[Value]) -> Result<Value, Fault> {
    let mut v = Value::Nil;
    for x in items.iter().rev() {
        v = Value::Obj(m.heap.pair(*x, v)?);
    }
    Ok(v)
}

/// A string object of `s`, copied once it is charged (or shared, for an
/// `Rc<str>`).
fn new_string<S: AsRef<str> + Into<Rc<str>>>(m: &mut Machine, s: S) -> R {
    m.ensure(HEADER + s.as_ref().len())?;
    val(Value::Obj(m.heap.string(s)?))
}

/// A string object of the text built in `text`.
fn text_string(m: &mut Machine, text: Text) -> R {
    m.ensure(HEADER + text.as_str().len())?;
    val(Value::Obj(m.heap.string_from(text)?))
}

fn vector_of(m: &Machine, v: Value, who: &str) -> Result<usize, Fault> {
    if let Value::Obj(h) = v
        && let Some(Obj::Vector(xs)) = m.heap.get(h)
    {
        return Ok(xs.len());
    }
    fail(format!("{who}: expected a vector, got {}", m.brief(v)))
}

// --- Numbers ---------------------------------------------------------

fn fold_ints(
    m: &mut Machine,
    args: &[Value],
    who: &str,
    start: i64,
    f: fn(i64, i64) -> Option<i64>,
) -> R {
    m.burn(args.len() as u64)?;
    let mut acc = start;
    for v in args {
        acc = f(acc, int(m, *v, who)?).ok_or_else(|| overflow(who))?;
    }
    val(Value::Int(acc))
}

fn add(m: &mut Machine, a: &[Value]) -> R {
    fold_ints(m, a, "+", 0, i64::checked_add)
}

fn mul(m: &mut Machine, a: &[Value]) -> R {
    fold_ints(m, a, "*", 1, i64::checked_mul)
}

fn sub(m: &mut Machine, a: &[Value]) -> R {
    want_at_least(a, 1, "-")?;
    let first = int(m, a[0], "-")?;
    if a.len() == 1 {
        return val(Value::Int(
            first.checked_neg().ok_or_else(|| overflow("-"))?,
        ));
    }
    let rest = fold_ints(m, &a[1..], "-", 0, i64::checked_add)?;
    let Action::Value(Value::Int(rest)) = rest else {
        return Err(Fault::internal("-"));
    };
    val(Value::Int(
        first.checked_sub(rest).ok_or_else(|| overflow("-"))?,
    ))
}

fn divide(m: &Machine, a: &[Value], who: &str, f: fn(i64, i64) -> Option<i64>) -> R {
    want(a, 2, who)?;
    let (x, y) = (int(m, a[0], who)?, int(m, a[1], who)?);
    if y == 0 {
        return fail(format!("{who}: division by zero"));
    }
    val(Value::Int(f(x, y).ok_or_else(|| overflow(who))?))
}

fn quotient(m: &mut Machine, a: &[Value]) -> R {
    divide(m, a, "quotient", i64::checked_div)
}

fn remainder(m: &mut Machine, a: &[Value]) -> R {
    divide(m, a, "remainder", i64::checked_rem)
}

fn modulo(m: &mut Machine, a: &[Value]) -> R {
    divide(m, a, "modulo", |x, y| {
        let r = x.checked_rem(y)?;
        Some(if r != 0 && ((r < 0) != (y < 0)) {
            r + y
        } else {
            r
        })
    })
}

fn compare(m: &mut Machine, a: &[Value], who: &str, f: fn(i64, i64) -> bool) -> R {
    want_at_least(a, 1, who)?;
    m.burn(a.len() as u64)?;
    let mut ok = true;
    for w in a.windows(2) {
        ok &= f(int(m, w[0], who)?, int(m, w[1], who)?);
    }
    if a.len() == 1 {
        int(m, a[0], who)?;
    }
    val(Value::Bool(ok))
}

fn num_eq(m: &mut Machine, a: &[Value]) -> R {
    compare(m, a, "=", |x, y| x == y)
}
fn lt(m: &mut Machine, a: &[Value]) -> R {
    compare(m, a, "<", |x, y| x < y)
}
fn gt(m: &mut Machine, a: &[Value]) -> R {
    compare(m, a, ">", |x, y| x > y)
}
fn le(m: &mut Machine, a: &[Value]) -> R {
    compare(m, a, "<=", |x, y| x <= y)
}
fn ge(m: &mut Machine, a: &[Value]) -> R {
    compare(m, a, ">=", |x, y| x >= y)
}

fn min(m: &mut Machine, a: &[Value]) -> R {
    want_at_least(a, 1, "min")?;
    let first = int(m, a[0], "min")?;
    fold_ints(m, &a[1..], "min", first, |x, y| Some(x.min(y)))
}

fn max(m: &mut Machine, a: &[Value]) -> R {
    want_at_least(a, 1, "max")?;
    let first = int(m, a[0], "max")?;
    fold_ints(m, &a[1..], "max", first, |x, y| Some(x.max(y)))
}

fn abs(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "abs")?;
    val(Value::Int(
        int(m, a[0], "abs")?
            .checked_abs()
            .ok_or_else(|| overflow("abs"))?,
    ))
}

fn bit_and(m: &mut Machine, a: &[Value]) -> R {
    fold_ints(m, a, "bit-and", -1, |x, y| Some(x & y))
}
fn bit_or(m: &mut Machine, a: &[Value]) -> R {
    fold_ints(m, a, "bit-or", 0, |x, y| Some(x | y))
}
fn bit_xor(m: &mut Machine, a: &[Value]) -> R {
    fold_ints(m, a, "bit-xor", 0, |x, y| Some(x ^ y))
}

fn shift(m: &Machine, a: &[Value], who: &str, left: bool) -> R {
    want(a, 2, who)?;
    let (x, n) = (int(m, a[0], who)?, int(m, a[1], who)?);
    if !(0..64).contains(&n) {
        return fail(format!("{who}: shift by {n}"));
    }
    val(Value::Int(if left { x << n } else { x >> n }))
}

fn shift_left(m: &mut Machine, a: &[Value]) -> R {
    shift(m, a, "shift-left", true)
}
fn shift_right(m: &mut Machine, a: &[Value]) -> R {
    shift(m, a, "shift-right", false)
}

// --- Predicates --------------------------------------------------------

fn obj_is(m: &Machine, v: Value, f: fn(&Obj) -> bool) -> bool {
    match v {
        Value::Obj(h) => m.heap.get(h).is_some_and(f),
        _ => false,
    }
}

fn pred(a: &[Value], who: &str, f: impl Fn(Value) -> bool) -> R {
    want(a, 1, who)?;
    val(Value::Bool(f(a[0])))
}

fn is_number(_: &mut Machine, a: &[Value]) -> R {
    pred(a, "number?", |v| matches!(v, Value::Int(_)))
}
fn is_null(_: &mut Machine, a: &[Value]) -> R {
    pred(a, "null?", |v| v == Value::Nil)
}
fn is_pair(m: &mut Machine, a: &[Value]) -> R {
    pred(a, "pair?", |v| obj_is(m, v, |o| matches!(o, Obj::Pair(..))))
}
fn is_list(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "list?")?;
    let ok = list_items(m, a[0], "list?").is_ok();
    val(Value::Bool(ok))
}
fn is_symbol(_: &mut Machine, a: &[Value]) -> R {
    pred(a, "symbol?", |v| matches!(v, Value::Sym(_)))
}
fn is_string(m: &mut Machine, a: &[Value]) -> R {
    pred(a, "string?", |v| obj_is(m, v, |o| matches!(o, Obj::Str(_))))
}
fn is_vector(m: &mut Machine, a: &[Value]) -> R {
    pred(a, "vector?", |v| {
        obj_is(m, v, |o| matches!(o, Obj::Vector(_)))
    })
}
fn is_map(m: &mut Machine, a: &[Value]) -> R {
    pred(a, "map?", |v| obj_is(m, v, |o| matches!(o, Obj::Map(_))))
}
fn is_procedure(m: &mut Machine, a: &[Value]) -> R {
    pred(a, "procedure?", |v| {
        matches!(v, Value::Builtin(_)) || obj_is(m, v, |o| matches!(o, Obj::Closure(..)))
    })
}
fn is_boolean(_: &mut Machine, a: &[Value]) -> R {
    pred(a, "boolean?", |v| matches!(v, Value::Bool(_)))
}
fn is_capability(_: &mut Machine, a: &[Value]) -> R {
    pred(a, "capability?", |v| matches!(v, Value::Cap(_)))
}
fn not(_: &mut Machine, a: &[Value]) -> R {
    pred(a, "not", |v| v == Value::Bool(false))
}
fn eq(_: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "eq?")?;
    val(Value::Bool(a[0] == a[1]))
}

fn equal(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "equal?")?;
    let mut work = m.heap.buf();
    work.push((a[0], a[1]))?;
    while let Some((x, y)) = work.pop() {
        m.burn(1)?;
        if x == y {
            continue;
        }
        let (Value::Obj(hx), Value::Obj(hy)) = (x, y) else {
            return val(Value::Bool(false));
        };
        let same = match (m.heap.get(hx), m.heap.get(hy)) {
            (Some(Obj::Pair(a1, d1)), Some(Obj::Pair(a2, d2))) => {
                work.push((*d1, *d2))?;
                work.push((*a1, *a2))?;
                true
            }
            (Some(Obj::Str(s1)), Some(Obj::Str(s2))) => s1 == s2,
            (Some(Obj::Vector(v1)), Some(Obj::Vector(v2))) => {
                if v1.len() != v2.len() {
                    false
                } else {
                    work.reserve(v1.len())?;
                    for pair in v1.iter().copied().zip(v2.iter().copied()) {
                        work.push(pair)?;
                    }
                    true
                }
            }
            (Some(Obj::Map(m1)), Some(Obj::Map(m2))) => {
                if m1.len() != m2.len() {
                    false
                } else {
                    work.reserve(m1.len())?;
                    let mut all = true;
                    for (k, v1) in m1 {
                        match m2.get(k) {
                            Some(v2) => work.push((*v1, *v2))?,
                            None => {
                                all = false;
                                break;
                            }
                        }
                    }
                    all
                }
            }
            _ => false,
        };
        if !same {
            return val(Value::Bool(false));
        }
    }
    val(Value::Bool(true))
}

// --- Lists ---------------------------------------------------------------

fn cons(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "cons")?;
    m.ensure(HEADER)?;
    val(Value::Obj(m.heap.pair(a[0], a[1])?))
}

fn car(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "car")?;
    val(pair(m, a[0], "car")?.0)
}

fn cdr(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "cdr")?;
    val(pair(m, a[0], "cdr")?.1)
}

fn list(m: &mut Machine, a: &[Value]) -> R {
    m.burn(a.len() as u64)?;
    m.ensure(HEADER * a.len())?;
    val(make_list(m, a)?)
}

fn length(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "length")?;
    let n = list_items(m, a[0], "length")?.len();
    val(Value::Int(n as i64))
}

fn reverse(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "reverse")?;
    let mut items = list_items(m, a[0], "reverse")?;
    items.reverse();
    m.ensure(HEADER * items.len())?;
    val(make_list(m, &items)?)
}

fn append(m: &mut Machine, a: &[Value]) -> R {
    let Some((last, init)) = a.split_last() else {
        return val(Value::Nil);
    };
    let mut items = m.heap.buf();
    for l in init {
        let more = list_items(m, *l, "append")?;
        items.extend_from_slice(&more)?;
    }
    m.ensure(HEADER * items.len())?;
    let mut v = *last;
    for x in items.iter().rev() {
        v = Value::Obj(m.heap.pair(*x, v)?);
    }
    val(v)
}

fn list_ref(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "list-ref")?;
    let k = int(m, a[1], "list-ref")?;
    let mut v = a[0];
    for _ in 0..k.max(0) {
        m.burn(1)?;
        v = pair(m, v, "list-ref")?.1;
    }
    if k < 0 {
        return fail(format!("list-ref: index {k}"));
    }
    val(pair(m, v, "list-ref")?.0)
}

fn list_to_vector(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "list->vector")?;
    let items = list_items(m, a[0], "list->vector")?;
    m.ensure(HEADER + SLOT * items.len())?;
    val(Value::Obj(m.heap.vector_of(&items)?))
}

fn vector_to_list(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "vector->list")?;
    let n = vector_of(m, a[0], "vector->list")?;
    m.burn(n as u64)?;
    m.ensure(HEADER * n)?;
    let items = vector_items(m, a[0])?;
    val(make_list(m, &items)?)
}

/// A copy of a vector's items, as working memory.
fn vector_items(m: &Machine, v: Value) -> Result<Buf<Value>, Fault> {
    let mut items = m.heap.buf();
    match v {
        Value::Obj(h) => match m.heap.get(h) {
            Some(Obj::Vector(xs)) => items.extend_from_slice(xs)?,
            _ => return Err(Fault::internal("vector")),
        },
        _ => return Err(Fault::internal("vector")),
    }
    Ok(items)
}

// --- Vectors ---------------------------------------------------------------

fn make_vector(m: &mut Machine, a: &[Value]) -> R {
    if a.is_empty() || a.len() > 2 {
        return fail("make-vector: expected a length and maybe a fill".into());
    }
    let n = int(m, a[0], "make-vector")?;
    if n < 0 {
        return fail(format!("make-vector: negative length {n}"));
    }
    let bytes = (n as u64)
        .checked_mul(SLOT as u64)
        .and_then(|b| b.checked_add(HEADER as u64))
        .and_then(|b| usize::try_from(b).ok())
        .ok_or(Fault::Fatal(Error::OutOfMemory))?;
    m.ensure(bytes)?;
    m.burn(n as u64 / 16 + 1)?;
    let fill = a.get(1).copied().unwrap_or(Value::Int(0));
    val(Value::Obj(m.heap.vector(n as usize, fill)?))
}

fn vector(m: &mut Machine, a: &[Value]) -> R {
    m.burn(a.len() as u64)?;
    m.ensure(HEADER + SLOT * a.len())?;
    val(Value::Obj(m.heap.vector_of(a)?))
}

fn vector_ref(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "vector-ref")?;
    let n = vector_of(m, a[0], "vector-ref")?;
    let i = index(m, a[1], n, "vector-ref")?;
    let Value::Obj(h) = a[0] else {
        return Err(Fault::internal("vector"));
    };
    match m.heap.get(h) {
        Some(Obj::Vector(xs)) => val(xs[i]),
        _ => Err(Fault::internal("vector")),
    }
}

fn vector_set(m: &mut Machine, a: &[Value]) -> R {
    want(a, 3, "vector-set!")?;
    let n = vector_of(m, a[0], "vector-set!")?;
    let i = index(m, a[1], n, "vector-set!")?;
    let Value::Obj(h) = a[0] else {
        return Err(Fault::internal("vector"));
    };
    m.heap.set_item(h, i, a[2]);
    val(Value::Unspecified)
}

fn vector_length(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "vector-length")?;
    val(Value::Int(vector_of(m, a[0], "vector-length")? as i64))
}

fn vector_fill(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "vector-fill!")?;
    let n = vector_of(m, a[0], "vector-fill!")?;
    m.burn(n as u64 / 16 + 1)?;
    if let Value::Obj(h) = a[0] {
        m.heap.fill(h, a[1]);
    }
    val(Value::Unspecified)
}

// --- Strings ---------------------------------------------------------------

fn string_length(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "string-length")?;
    val(Value::Int(m.str_of(a[0], "string-length")?.len() as i64))
}

/// The byte at `i`, as an integer: strings are UTF-8, indexed by byte.
fn string_ref(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "string-ref")?;
    let s = m.str_of(a[0], "string-ref")?;
    let i = index(m, a[1], s.len(), "string-ref")?;
    val(Value::Int(s.as_bytes()[i] as i64))
}

fn substring(m: &mut Machine, a: &[Value]) -> R {
    want(a, 3, "substring")?;
    let s = m.str_of(a[0], "substring")?;
    let start = int(m, a[1], "substring")?;
    let end = int(m, a[2], "substring")?;
    if start < 0 || end < start || end as u64 > s.len() as u64 {
        return fail(format!(
            "substring: {start}..{end} out of range for length {}",
            s.len()
        ));
    }
    let (start, end) = (start as usize, end as usize);
    if !s.is_char_boundary(start) || !s.is_char_boundary(end) {
        return fail(format!("substring: {start}..{end} cuts a character"));
    }
    m.burn((end - start) as u64 / 16 + 1)?;
    new_string(m, &s[start..end])
}

fn string_append(m: &mut Machine, a: &[Value]) -> R {
    let mut total = 0usize;
    for v in a {
        total = total.saturating_add(m.str_of(*v, "string-append")?.len());
    }
    m.burn(total as u64 / 16 + a.len() as u64)?;
    // The text and the string object both exist for a moment.
    m.ensure(total.saturating_mul(2).saturating_add(HEADER))?;
    let mut text = m.heap.text();
    for v in a {
        text.push_str(&m.str_of(*v, "string-append")?)?;
    }
    text_string(m, text)
}

fn string_eq(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "string=?")?;
    let (x, y) = (m.str_of(a[0], "string=?")?, m.str_of(a[1], "string=?")?);
    m.burn(x.len().min(y.len()) as u64 / 16 + 1)?;
    val(Value::Bool(x == y))
}

fn string_lt(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "string<?")?;
    let (x, y) = (m.str_of(a[0], "string<?")?, m.str_of(a[1], "string<?")?);
    m.burn(x.len().min(y.len()) as u64 / 16 + 1)?;
    val(Value::Bool(x < y))
}

fn number_to_string(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "number->string")?;
    let n = int(m, a[0], "number->string")?;
    let mut text = m.heap.text();
    write!(text, "{n}").map_err(|_| Fault::Fatal(Error::OutOfMemory))?;
    text_string(m, text)
}

fn string_to_number(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "string->number")?;
    let s = m.str_of(a[0], "string->number")?;
    m.burn(s.len() as u64 / 16 + 1)?;
    val(s.parse::<i64>().map_or(Value::Bool(false), Value::Int))
}

fn symbol_to_string(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "symbol->string")?;
    let Value::Sym(s) = a[0] else {
        return fail(format!(
            "symbol->string: expected a symbol, got {}",
            m.brief(a[0])
        ));
    };
    let name = m.heap.name_rc(s);
    new_string(m, name)
}

fn string_to_symbol(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "string->symbol")?;
    let s = m.str_of(a[0], "string->symbol")?;
    m.burn(s.len() as u64 / 16 + 1)?;
    m.ensure(SYM_BYTES + s.len())?;
    val(Value::Sym(m.heap.intern(&s)?))
}

/// A string from a vector or list of Unicode code points.
fn codes_to_string(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "codes->string")?;
    let is_vector = matches!(a[0], Value::Obj(h) if matches!(m.heap.get(h), Some(Obj::Vector(_))));
    let codes = if is_vector {
        vector_items(m, a[0])?
    } else {
        list_items(m, a[0], "codes->string")?
    };
    m.burn(codes.len() as u64 / 4 + 1)?;
    m.ensure(HEADER + 8 * codes.len())?;
    let mut text = m.heap.text();
    for c in codes.iter() {
        let n = int(m, *c, "codes->string")?;
        match u32::try_from(n).ok().and_then(char::from_u32) {
            Some(ch) => text.push(ch)?,
            None => return fail(format!("codes->string: {n} is not a character")),
        }
    }
    text_string(m, text)
}

/// The written form of any value, as a string.
fn repr(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "repr")?;
    let limit = (m.fuel.min(1 << 20) as usize).min(m.heap.room() / 2);
    let mut text = m.heap.text();
    m.write_repr(a[0], &mut text, limit)?;
    m.burn(text.as_str().len() as u64 / 16 + 1)?;
    text_string(m, text)
}

// --- Maps ------------------------------------------------------------------

fn map_handle(m: &Machine, v: Value, who: &str) -> Result<Handle, Fault> {
    if let Value::Obj(h) = v
        && let Some(Obj::Map(_)) = m.heap.get(h)
    {
        return Ok(h);
    }
    fail(format!("{who}: expected a map, got {}", m.brief(v)))
}

fn make_map(m: &mut Machine, a: &[Value]) -> R {
    want(a, 0, "make-map")?;
    m.ensure(HEADER)?;
    val(Value::Obj(m.heap.map()?))
}

fn map_ref(m: &mut Machine, a: &[Value]) -> R {
    if !(2..=3).contains(&a.len()) {
        return fail("map-ref: expected a map, a key and maybe a default".into());
    }
    let h = map_handle(m, a[0], "map-ref")?;
    let k = m.key(a[1], "map-ref")?;
    let found = match m.heap.get(h) {
        Some(Obj::Map(map)) => map.get(&k).copied(),
        _ => None,
    };
    match (found, a.get(2)) {
        (Some(v), _) => val(v),
        (None, Some(default)) => val(*default),
        (None, None) => fail(format!("map-ref: no key {}", m.brief(a[1]))),
    }
}

fn map_set(m: &mut Machine, a: &[Value]) -> R {
    want(a, 3, "map-set!")?;
    let h = map_handle(m, a[0], "map-set!")?;
    let k = m.key(a[1], "map-set!")?;
    m.ensure(k.bytes())?;
    m.heap.map_set(h, k, a[2])?;
    val(Value::Unspecified)
}

fn map_delete(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "map-delete!")?;
    let h = map_handle(m, a[0], "map-delete!")?;
    let k = m.key(a[1], "map-delete!")?;
    m.heap.map_delete(h, &k);
    val(Value::Unspecified)
}

fn map_has(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "map-has?")?;
    let h = map_handle(m, a[0], "map-has?")?;
    let k = m.key(a[1], "map-has?")?;
    let has = matches!(m.heap.get(h), Some(Obj::Map(map)) if map.contains_key(&k));
    val(Value::Bool(has))
}

fn map_count(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "map-count")?;
    let h = map_handle(m, a[0], "map-count")?;
    let n = match m.heap.get(h) {
        Some(Obj::Map(map)) => map.len(),
        _ => 0,
    };
    val(Value::Int(n as i64))
}

/// The keys, sorted, as a list.
fn map_keys(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "map-keys")?;
    let h = map_handle(m, a[0], "map-keys")?;
    let mut keys: Buf<Key> = m.heap.buf();
    if let Some(Obj::Map(map)) = m.heap.get(h) {
        keys.reserve(map.len())?;
        for k in map.keys() {
            keys.push(k.clone())?;
        }
    }
    keys.sort();
    m.burn(keys.len() as u64 + 1)?;
    let bytes: usize = keys
        .iter()
        .map(|k| {
            HEADER
                + match k {
                    Key::Str(s) => HEADER + s.len(),
                    _ => 0,
                }
        })
        .sum();
    m.ensure(bytes)?;
    let mut values = m.heap.buf();
    values.reserve(keys.len())?;
    for k in keys.drain() {
        values.push(match k {
            Key::Bool(b) => Value::Bool(b),
            Key::Int(n) => Value::Int(n),
            Key::Sym(s) => Value::Sym(s),
            Key::Str(s) => Value::Obj(m.heap.string(s)?),
        })?;
    }
    val(make_list(m, &values)?)
}

// --- Control -----------------------------------------------------------------

fn apply(m: &mut Machine, a: &[Value]) -> R {
    want_at_least(a, 2, "apply")?;
    let mut args = m.heap.buf();
    args.extend_from_slice(&a[1..a.len() - 1])?;
    let rest = list_items(m, a[a.len() - 1], "apply")?;
    args.extend_from_slice(&rest)?;
    Ok(Action::Call(a[0], args))
}

/// The most an error's message holds: it leaves the package as a
/// plain string, outside the budget.
const ERROR_TEXT: usize = 4096;

fn error(m: &mut Machine, a: &[Value]) -> R {
    want_at_least(a, 1, "error")?;
    let mut text = m.heap.text();
    match m.str_of(a[0], "error") {
        Ok(s) => text.push_str(&s[..floor_char(&s, ERROR_TEXT)])?,
        Err(_) => text.push_str(&m.brief(a[0]))?,
    }
    for v in &a[1..] {
        if text.as_str().len() >= ERROR_TEXT {
            text.push_str(" ...")?;
            break;
        }
        text.push(' ')?;
        text.push_str(&m.brief(*v))?;
    }
    Err(Fault::Error(text.as_str().into()))
}

/// The largest character boundary of `s` at most `max`.
fn floor_char(s: &str, max: usize) -> usize {
    let mut i = max.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn raise(_: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "raise")?;
    Err(Fault::Raise(a[0]))
}

/// `(eval-in bindings source)`: compiles `source` with nothing visible
/// but the base library and `bindings`, an association list of
/// `(symbol . value)`, and runs it. Not the caller's locals, not its
/// module's globals, not `caps` or `state`: only what it was handed.
fn eval_in(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "eval-in")?;
    let source = m.str_of(a[1], "eval-in")?;
    m.burn(source.len() as u64 / 16 + 1)?;
    let mut names = m.heap.buf();
    let mut values = m.heap.buf();
    for binding in list_items(m, a[0], "eval-in")?.iter() {
        match pair(m, *binding, "eval-in")? {
            (Value::Sym(s), v) => {
                names.push(s)?;
                values.push(v)?;
            }
            _ => return fail("eval-in: bindings are (symbol . value) pairs".into()),
        }
    }
    // The arguments are rooted on the VM's stack, so a collection can
    // make room if reading runs out; then it is tried once more.
    let forms = match read_all(&source, &mut m.heap) {
        Err(ReadError::OutOfMemory) => {
            m.collect();
            read_all(&source, &mut m.heap)
        }
        other => other,
    }
    .map_err(|e| match e {
        ReadError::Syntax(e) => Fault::Error(format!("eval-in: syntax error: {e}")),
        ReadError::OutOfMemory => Fault::Fatal(Error::OutOfMemory),
    })?;
    let mut no_macros = HashMap::new();
    let code = m.compile(&names, &forms, Mode::Isolated, &mut no_macros)?;
    m.ensure(HEADER)?;
    let f = Value::Obj(m.heap.closure(code, &[])?);
    Ok(Action::Call(f, values))
}

// --- The host, through capabilities ----------------------------------------------

fn cap_id(m: &Machine, v: Value, who: &str) -> Result<CapId, Fault> {
    match v {
        Value::Cap(i) => m
            .heap
            .caps()
            .get(i as usize)
            .copied()
            .ok_or_else(|| Fault::internal("capability index")),
        _ => fail(format!("{who}: not a capability: {}", m.brief(v))),
    }
}

fn invoke(m: &mut Machine, cap: CapId, request: Request, who: &str) -> Result<Reply, Fault> {
    m.burn(1)?;
    m.host
        .invoke(&m.name, cap, request)
        .map_err(|e| Fault::Error(format!("{who}: {e}")))
}

fn read_file(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "read-file")?;
    let cap = cap_id(m, a[0], "read-file")?;
    let path = m.str_of(a[1], "read-file")?;
    // The host refuses a file that can't fit, so nothing larger than
    // the package's budget is ever read into memory.
    let max = m.heap.room().saturating_sub(HEADER);
    let Reply::Text(text) = invoke(m, cap, Request::Read { path, max }, "read-file")? else {
        return Err(Fault::internal("read-file reply"));
    };
    m.burn(text.len() as u64 / 16)?;
    new_string(m, text)
}

fn narrow(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "narrow")?;
    let cap = cap_id(m, a[0], "narrow")?;
    let dir = m.str_of(a[1], "narrow")?;
    m.ensure(CAP_BYTES)?;
    let Reply::Cap(id) = invoke(m, cap, Request::Narrow(dir), "narrow")? else {
        return Err(Fault::internal("narrow reply"));
    };
    val(m.add_cap(id).map_err(Fault::Fatal)?)
}

/// `(buffer-read cap [start end])`: `(version text)`, the whole text
/// or that of bytes `start` to `end`.
fn buffer_read(m: &mut Machine, a: &[Value]) -> R {
    if a.len() != 3 {
        want(a, 1, "buffer-read")?;
    }
    let cap = cap_id(m, a[0], "buffer-read")?;
    let range = match a {
        [_, start, end] => Some((
            offset(m, *start, "buffer-read")?,
            offset(m, *end, "buffer-read")?,
        )),
        _ => None,
    };
    // As for files: the host refuses a buffer that can't fit.
    let max = m.heap.room().saturating_sub(3 * HEADER);
    let Reply::Snapshot(version, text) =
        invoke(m, cap, Request::BufferRead { range, max }, "buffer-read")?
    else {
        return Err(Fault::internal("buffer-read reply"));
    };
    m.burn(text.len() as u64 / 16)?;
    m.ensure(3 * HEADER + text.len())?;
    let text = Value::Obj(m.heap.string(text)?);
    val(make_list(m, &[Value::Int(version as i64), text])?)
}

/// `(buffer-selections cap)`: `(version ((anchor head) ...))`, the
/// buffer's selections as byte offsets into that version, the primary
/// first. A read on the buffer capability.
fn buffer_selections(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "buffer-selections")?;
    let cap = cap_id(m, a[0], "buffer-selections")?;
    let Reply::Selections(version, selections) =
        invoke(m, cap, Request::BufferSelections, "buffer-selections")?
    else {
        return Err(Fault::internal("buffer-selections reply"));
    };
    m.burn(selections.len() as u64 + 1)?;
    let mut pairs = Value::Nil;
    for (anchor, head) in selections.into_iter().rev() {
        let pair = make_list(m, &[Value::Int(anchor as i64), Value::Int(head as i64)])?;
        pairs = Value::Obj(m.heap.pair(pair, pairs)?);
    }
    val(make_list(m, &[Value::Int(version as i64), pairs])?)
}

/// A byte offset or a line number: an integer, not negative.
fn offset(m: &mut Machine, v: Value, who: &str) -> Result<usize, Fault> {
    let n = int(m, v, who)?;
    if n < 0 {
        return fail(format!("{who}: negative offset"));
    }
    Ok(n as usize)
}

/// Asks the host about the buffer's lines: `(version . numbers)`.
fn line_read(m: &mut Machine, cap: Value, query: LineQuery, who: &'static str) -> R {
    let cap = cap_id(m, cap, who)?;
    let Reply::Lines(version, answer) = invoke(m, cap, Request::BufferLines(query), who)? else {
        return Err(Fault::internal("line read reply"));
    };
    m.burn(1)?;
    let version = Value::Int(version as i64);
    let n = |x: usize| Value::Int(x as i64);
    let list = match answer {
        LineAnswer::Count(count) => make_list(m, &[version, n(count)])?,
        LineAnswer::Line(line) => make_list(m, &[version, n(line)])?,
        LineAnswer::Bounds {
            start,
            content_end,
            end,
        } => make_list(m, &[version, n(start), n(content_end), n(end)])?,
    };
    val(list)
}

/// `(buffer-line-count cap)`: `(version count)`.
fn buffer_line_count(m: &mut Machine, a: &[Value]) -> R {
    want(a, 1, "buffer-line-count")?;
    line_read(m, a[0], LineQuery::Count, "buffer-line-count")
}

/// `(buffer-line-of cap at)`: `(version line)`, the line byte `at` is in.
fn buffer_line_of(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "buffer-line-of")?;
    let at = offset(m, a[1], "buffer-line-of")?;
    line_read(m, a[0], LineQuery::Of(at), "buffer-line-of")
}

/// `(buffer-line cap line)`: `(version start content-end end)`.
fn buffer_line(m: &mut Machine, a: &[Value]) -> R {
    want(a, 2, "buffer-line")?;
    let line = offset(m, a[1], "buffer-line")?;
    line_read(m, a[0], LineQuery::Bounds(line), "buffer-line")
}

/// `(buffer-edit cap version ((start end text) ...) [((anchor head) ...)])`:
/// one transaction, against the version it read. Byte offsets into that
/// version; the selections, if given, are where they land, as offsets
/// into the new one.
fn buffer_edit(m: &mut Machine, a: &[Value]) -> R {
    if a.len() != 4 {
        want(a, 3, "buffer-edit")?;
    }
    let cap = cap_id(m, a[0], "buffer-edit")?;
    let base = int(m, a[1], "buffer-edit")?;
    let mut changes = m.heap.buf();
    for change in list_items(m, a[2], "buffer-edit")?.iter() {
        let parts = list_items(m, *change, "buffer-edit")?;
        let [start, end, text] = parts[..] else {
            return fail("buffer-edit: each change is (start end text)".into());
        };
        let (start, end) = (int(m, start, "buffer-edit")?, int(m, end, "buffer-edit")?);
        if start < 0 || end < 0 {
            return fail("buffer-edit: negative offset".into());
        }
        let text = m.str_of(text, "buffer-edit")?;
        m.burn(text.len() as u64 / 16 + 1)?;
        changes.push((start as usize, end as usize, text))?;
    }
    let mut selections = m.heap.buf();
    if let Some(list) = a.get(3) {
        for pair in list_items(m, *list, "buffer-edit")?.iter() {
            let parts = list_items(m, *pair, "buffer-edit")?;
            let [anchor, head] = parts[..] else {
                return fail("buffer-edit: each selection is (anchor head)".into());
            };
            let (anchor, head) = (int(m, anchor, "buffer-edit")?, int(m, head, "buffer-edit")?);
            if anchor < 0 || head < 0 {
                return fail("buffer-edit: negative offset".into());
            }
            m.burn(1)?;
            selections.push((anchor as usize, head as usize))?;
        }
    }
    let request = Request::BufferEdit {
        base: base.max(0) as u64,
        changes: &changes,
        selections: (a.len() == 4).then_some(&selections[..]),
    };
    let Reply::Version(version) = invoke(m, cap, request, "buffer-edit")? else {
        return Err(Fault::internal("buffer-edit reply"));
    };
    val(Value::Int(version as i64))
}

/// `(buffer-open cap name text)`: shows `text` in the package's own
/// read-only buffer `name`, opening it or bringing it up to date. It
/// says what, never where.
fn buffer_open(m: &mut Machine, a: &[Value]) -> R {
    want(a, 3, "buffer-open")?;
    let cap = cap_id(m, a[0], "buffer-open")?;
    let name = m.str_of(a[1], "buffer-open")?;
    let text = m.str_of(a[2], "buffer-open")?;
    m.burn(text.len() as u64 / 16 + 1)?;
    let request = Request::BufferOpen { name, text };
    let Reply::Opened = invoke(m, cap, request, "buffer-open")? else {
        return Err(Fault::internal("buffer-open reply"));
    };
    val(Value::Unspecified)
}
