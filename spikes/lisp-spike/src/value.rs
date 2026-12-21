//! Values and heap objects.

use std::collections::HashMap;
use std::rc::Rc;

use crate::compile::Proto;
use crate::heap::{ENTRY, HEADER, SLOT};
use crate::reader::Sym;

/// A reference to a heap object: its slot and the slot's generation,
/// so a handle to a collected object can never reach the object that
/// reuses its slot.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Handle {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

/// A value. Copy, 16 bytes; everything larger lives in the heap.
///
/// `Cap(i)` is entry `i` of the engine's own capability list: an index
/// that means nothing in another engine, and that no operation in the
/// language can make from a number.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Value {
    Nil,
    Unspecified,
    Bool(bool),
    Int(i64),
    Sym(Sym),
    Builtin(u16),
    Cap(u32),
    Obj(Handle),
}

pub(crate) enum Obj {
    Pair(Value, Value),
    /// Immutable text.
    Str(Rc<str>),
    Vector(Vec<Value>),
    Map(HashMap<Key, Value>),
    /// Compiled code and the environment it was made in.
    Closure(Rc<Proto>, Option<Handle>),
    /// One frame of variables and its parent: what closures capture.
    Env(Vec<Value>, Option<Handle>),
}

/// What a map can be keyed by: values compared by content.
#[derive(Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub(crate) enum Key {
    Bool(bool),
    Int(i64),
    Sym(Sym),
    Str(Rc<str>),
}

impl Key {
    pub(crate) fn bytes(&self) -> usize {
        ENTRY
            + match self {
                Key::Str(s) => s.len(),
                _ => 0,
            }
    }
}

impl Obj {
    /// What the object is charged against the budget: an estimate of
    /// its slot and payload, not the allocator's exact bytes.
    pub(crate) fn size(&self) -> usize {
        HEADER
            + match self {
                Obj::Pair(..) | Obj::Closure(..) => 0,
                Obj::Str(s) => s.len(),
                Obj::Vector(v) | Obj::Env(v, _) => SLOT * v.len(),
                Obj::Map(m) => m.keys().map(Key::bytes).sum(),
            }
    }
}
