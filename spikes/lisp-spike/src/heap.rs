//! The heap, and the one gate to the memory budget.
//!
//! Everything an engine keeps that grows with what its package does is
//! charged here, before it is allocated, by one private function,
//! [`Heap::charge`]:
//!
//! - objects: pairs, strings, vectors, maps, closures, environments,
//!   and the entries a map grows by;
//! - symbols, names included, and the aliases macro expansion makes;
//! - compiled code, for as long as anything holds it;
//! - call frames;
//! - the capability list.
//!
//! The types make any other way fail to compile:
//!
//! - a [`Handle`], a [`Sym`] and a [`Code`] can only be made in this
//!   module, since their fields are private. Every function here that
//!   makes one charges first, and returns [`OutOfMemory`] without
//!   allocating if the charge doesn't fit;
//! - nothing outside reaches an object mutably. The setters here change
//!   a slot in place, and the one that can grow an object (`map_set`)
//!   charges the growth first;
//! - the symbol table, the capability list and the counters are
//!   private fields, and [`Frames`] is the only way to push a frame;
//! - what is charged is computed here, from what is stored. A caller
//!   can't choose the amount.
//!
//! What this does not cover is memory a builtin uses while it works (a
//! string being built, a list read into a `Vec`), the VM's value stack
//! and its table of globals, and the compiler's working memory. The
//! builtins check their temporaries with `Machine::ensure` before
//! building them, by rule rather than by type; the rest is bounded by
//! fuel and by what is charged.
//!
//! Objects live in slots, reached by handles, and are collected by mark
//! and sweep. No reference counting, so cycles are collected like
//! anything else, and no `unsafe`: a handle is an index and a
//! generation, checked on every access.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::rc::{Rc, Weak};

use crate::compile::{Op, Proto};
use crate::host::CapId;
use crate::reader::Datum;
use crate::value::{Key, Obj, Value};

/// Charged per object, on top of its payload: the slot, the object's
/// tag and its allocation.
pub(crate) const HEADER: usize = 64;
/// Charged per value in a vector or an environment.
pub(crate) const SLOT: usize = 16;
/// Charged per entry in a map, on top of a string key's bytes.
pub(crate) const ENTRY: usize = 64;
/// Charged per call frame.
pub(crate) const FRAME_BYTES: usize = 128;
/// Charged per entry in the capability list.
pub(crate) const CAP_BYTES: usize = 64;
/// Charged per compiled function, besides its code, constants and
/// quoted data.
pub(crate) const PROTO_BYTES: usize = 128;
/// Charged per symbol, besides its name.
pub(crate) const SYM_BYTES: usize = 64;
/// The collector doesn't run before this much is allocated.
const MIN_GC: usize = 1 << 20;

/// A charge didn't fit in the budget. Nothing was allocated.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct OutOfMemory;

/// A reference to a heap object: its slot and the slot's generation,
/// so a handle to a collected object can never reach the object that
/// reuses its slot. Only the heap makes one, when it stores an object
/// it has charged.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Handle {
    index: u32,
    generation: u32,
}

/// An interned symbol. Only the heap makes one, when it interns a name
/// it has charged, or an alias.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub(crate) struct Sym(u32);

/// Compiled code the heap has admitted, and charged. Only the heap
/// makes one ([`Heap::admit`]); a closure and a frame hold this, never
/// a bare `Proto`, so no code runs that wasn't charged.
#[derive(Clone)]
pub(crate) struct Code(Rc<Proto>);

impl Deref for Code {
    type Target = Proto;
    fn deref(&self) -> &Proto {
        &self.0
    }
}

impl Code {
    /// The function compiled inside this one at `i`: it was charged
    /// with this one, when this one was admitted.
    pub(crate) fn inner(&self, i: usize) -> Option<Code> {
        self.0.protos.get(i).map(|p| Code(p.clone()))
    }
}

/// What a charge is for, so that each kind can be given back.
#[derive(Clone, Copy)]
enum Kind {
    Objects,
    Frames,
    Symbols,
    Code,
    Caps,
}

struct Slot {
    generation: u32,
    /// What this object was charged.
    size: usize,
    marked: bool,
    obj: Option<Obj>,
}

/// One engine's symbols. A macro expansion adds aliases: fresh symbols
/// that print like the original but that no source text can name.
#[derive(Default)]
struct Symbols {
    names: Vec<Rc<str>>,
    ids: HashMap<Rc<str>, Sym>,
    alias_of: Vec<Option<Sym>>,
}

pub(crate) struct Heap {
    slots: Vec<Slot>,
    free: Vec<u32>,
    limit: usize,
    /// What is charged, by `Kind`. Only `charge` adds to it.
    charged: [usize; 5],
    symbols: Symbols,
    /// Every function admitted, with what it is charged. Code lives
    /// outside the slots, as long as a closure, a frame or a chunk
    /// holds it; a collection drops the entries of dead code.
    code: Vec<(Weak<Proto>, usize)>,
    /// `Value::Cap(i)` is `caps[i]`.
    caps: Vec<CapId>,
    next_gc: usize,
    allocated: bool,
    /// Collect at every instruction that allocated (property tests).
    pub(crate) stress: bool,
    pub(crate) collections: usize,
}

impl Heap {
    pub(crate) fn new(limit: usize) -> Heap {
        Heap {
            slots: Vec::new(),
            free: Vec::new(),
            limit,
            charged: [0; 5],
            symbols: Symbols::default(),
            code: Vec::new(),
            caps: Vec::new(),
            next_gc: MIN_GC,
            allocated: false,
            stress: false,
            collections: 0,
        }
    }

    // --- The gate ---------------------------------------------------------

    /// Charges `bytes` against the budget, or refuses without charging
    /// anything. Every allocation in this module is preceded by one call
    /// to this, and nothing outside it can add to what is charged.
    fn charge(&mut self, kind: Kind, bytes: usize) -> Result<(), OutOfMemory> {
        let total = self.total().checked_add(bytes).ok_or(OutOfMemory)?;
        if total > self.limit {
            return Err(OutOfMemory);
        }
        self.charged[kind as usize] += bytes;
        Ok(())
    }

    fn refund(&mut self, kind: Kind, bytes: usize) {
        let c = &mut self.charged[kind as usize];
        *c = c.saturating_sub(bytes);
    }

    // --- The budget ---------------------------------------------------------

    pub(crate) fn limit(&self) -> usize {
        self.limit
    }

    pub(crate) fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
    }

    pub(crate) fn total(&self) -> usize {
        self.charged.iter().sum()
    }

    /// Whether `bytes` more would fit. A question: it charges nothing.
    pub(crate) fn fits(&self, bytes: usize) -> bool {
        self.total()
            .checked_add(bytes)
            .is_some_and(|t| t <= self.limit)
    }

    pub(crate) fn room(&self) -> usize {
        self.limit.saturating_sub(self.total())
    }

    pub(crate) fn objects(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    // --- Objects --------------------------------------------------------------

    /// Stores an object whose `size` has been charged.
    fn store(&mut self, size: usize, obj: Obj) -> Handle {
        self.allocated = true;
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.obj = Some(obj);
            slot.size = size;
            Handle {
                index,
                generation: slot.generation,
            }
        } else {
            self.slots.push(Slot {
                generation: 0,
                size,
                marked: false,
                obj: Some(obj),
            });
            Handle {
                index: (self.slots.len() - 1) as u32,
                generation: 0,
            }
        }
    }

    /// Charges `size`, then builds the object and stores it: what it
    /// holds is allocated only once the charge fits.
    fn object(&mut self, size: usize, build: impl FnOnce() -> Obj) -> Result<Handle, OutOfMemory> {
        self.charge(Kind::Objects, size)?;
        Ok(self.store(size, build()))
    }

    pub(crate) fn pair(&mut self, car: Value, cdr: Value) -> Result<Handle, OutOfMemory> {
        self.object(HEADER, || Obj::Pair(car, cdr))
    }

    /// A string. Given a `&str` or a `String`, the text is copied only
    /// once it is charged; given an `Rc<str>`, it is shared.
    pub(crate) fn string<S>(&mut self, text: S) -> Result<Handle, OutOfMemory>
    where
        S: AsRef<str> + Into<Rc<str>>,
    {
        let size = HEADER.checked_add(text.as_ref().len()).ok_or(OutOfMemory)?;
        self.object(size, || Obj::Str(text.into()))
    }

    /// A vector of `n` copies of `fill`.
    pub(crate) fn vector(&mut self, n: usize, fill: Value) -> Result<Handle, OutOfMemory> {
        let size = SLOT
            .checked_mul(n)
            .and_then(|b| b.checked_add(HEADER))
            .ok_or(OutOfMemory)?;
        self.object(size, || Obj::Vector(vec![fill; n]))
    }

    /// A vector of `items`.
    pub(crate) fn vector_of(&mut self, items: &[Value]) -> Result<Handle, OutOfMemory> {
        self.object(HEADER + SLOT * items.len(), || Obj::Vector(items.to_vec()))
    }

    /// An empty map; `map_set` grows it.
    pub(crate) fn map(&mut self) -> Result<Handle, OutOfMemory> {
        self.object(HEADER, || Obj::Map(HashMap::new()))
    }

    pub(crate) fn closure(
        &mut self,
        code: Code,
        env: Option<Handle>,
    ) -> Result<Handle, OutOfMemory> {
        self.object(HEADER, || Obj::Closure(code, env))
    }

    /// An environment of `size` variables, the first ones `values`, the
    /// rest unspecified.
    pub(crate) fn env(
        &mut self,
        values: &[Value],
        size: usize,
        parent: Option<Handle>,
    ) -> Result<Handle, OutOfMemory> {
        let size = size.max(values.len());
        let bytes = SLOT
            .checked_mul(size)
            .and_then(|b| b.checked_add(HEADER))
            .ok_or(OutOfMemory)?;
        self.object(bytes, || {
            let mut slots = Vec::with_capacity(size);
            slots.extend_from_slice(values);
            slots.resize(size, Value::Unspecified);
            Obj::Env(slots, parent)
        })
    }

    pub(crate) fn get(&self, h: Handle) -> Option<&Obj> {
        let slot = self.slots.get(h.index as usize)?;
        if slot.generation != h.generation {
            return None;
        }
        slot.obj.as_ref()
    }

    fn get_mut(&mut self, h: Handle) -> Option<&mut Slot> {
        let slot = self.slots.get_mut(h.index as usize)?;
        if slot.generation != h.generation || slot.obj.is_none() {
            return None;
        }
        Some(slot)
    }

    /// Sets item `i` of a vector or an environment, in place. Whether
    /// there was one.
    pub(crate) fn set_item(&mut self, h: Handle, i: usize, v: Value) -> bool {
        match self.get_mut(h).and_then(|s| s.obj.as_mut()) {
            Some(Obj::Vector(xs) | Obj::Env(xs, _)) => match xs.get_mut(i) {
                Some(x) => {
                    *x = v;
                    true
                }
                None => false,
            },
            _ => false,
        }
    }

    /// Sets every item of a vector, in place.
    pub(crate) fn fill(&mut self, h: Handle, v: Value) {
        if let Some(Obj::Vector(xs)) = self.get_mut(h).and_then(|s| s.obj.as_mut()) {
            xs.fill(v);
        }
    }

    /// Sets `key` in a map. A new key grows the map, and is charged
    /// before it is added.
    pub(crate) fn map_set(&mut self, h: Handle, key: Key, v: Value) -> Result<(), OutOfMemory> {
        let is_new = match self.get(h) {
            Some(Obj::Map(m)) => !m.contains_key(&key),
            _ => return Ok(()),
        };
        let bytes = if is_new { key.bytes() } else { 0 };
        self.charge(Kind::Objects, bytes)?;
        if let Some(slot) = self.get_mut(h)
            && let Some(Obj::Map(m)) = slot.obj.as_mut()
        {
            m.insert(key, v);
            slot.size += bytes;
        }
        Ok(())
    }

    /// Removes `key` from a map, and gives back what it was charged.
    pub(crate) fn map_delete(&mut self, h: Handle, key: &Key) {
        let mut freed = 0;
        if let Some(slot) = self.get_mut(h)
            && let Some(Obj::Map(m)) = slot.obj.as_mut()
            && m.remove(key).is_some()
        {
            freed = key.bytes().min(slot.size);
            slot.size -= freed;
        }
        self.refund(Kind::Objects, freed);
    }

    // --- Symbols ------------------------------------------------------------

    /// The symbol named `name`, interned and charged for its name if it
    /// is new.
    pub(crate) fn intern(&mut self, name: &str) -> Result<Sym, OutOfMemory> {
        if let Some(&s) = self.symbols.ids.get(name) {
            return Ok(s);
        }
        let bytes = SYM_BYTES.checked_add(name.len()).ok_or(OutOfMemory)?;
        self.charge(Kind::Symbols, bytes)?;
        let s = Sym(self.symbols.names.len() as u32);
        let name: Rc<str> = name.into();
        self.symbols.names.push(name.clone());
        self.symbols.alias_of.push(None);
        self.symbols.ids.insert(name, s);
        Ok(s)
    }

    /// A fresh symbol standing for `orig` in one macro expansion. It
    /// shares `orig`'s name.
    pub(crate) fn alias(&mut self, orig: Sym) -> Result<Sym, OutOfMemory> {
        self.charge(Kind::Symbols, SYM_BYTES)?;
        let s = Sym(self.symbols.names.len() as u32);
        let name = self.symbols.names[orig.0 as usize].clone();
        self.symbols.names.push(name);
        self.symbols.alias_of.push(Some(orig));
        Ok(s)
    }

    /// The symbol named `name`, if it exists. Interns nothing.
    pub(crate) fn symbol(&self, name: &str) -> Option<Sym> {
        self.symbols.ids.get(name).copied()
    }

    pub(crate) fn name(&self, s: Sym) -> &str {
        &self.symbols.names[s.0 as usize]
    }

    /// The symbol an alias stands for, through any number of
    /// expansions; a plain symbol is its own root.
    pub(crate) fn root(&self, mut s: Sym) -> Sym {
        while let Some(orig) = self.symbols.alias_of[s.0 as usize] {
            s = orig;
        }
        s
    }

    // --- Code -------------------------------------------------------------

    /// Admits compiled code: charges it, and every function inside it,
    /// for as long as each lives. Only admitted code can be run.
    pub(crate) fn admit(&mut self, proto: Rc<Proto>) -> Result<Code, OutOfMemory> {
        let mut parts = Vec::new();
        code_parts(&proto, &mut parts);
        let bytes = parts
            .iter()
            .try_fold(0usize, |sum, (_, b)| sum.checked_add(*b))
            .ok_or(OutOfMemory)?;
        self.charge(Kind::Code, bytes)?;
        self.code.extend(parts);
        Ok(Code(proto))
    }

    // --- Capabilities ---------------------------------------------------------

    /// Adds a capability to the engine's list; returns its index.
    pub(crate) fn add_cap(&mut self, id: CapId) -> Result<u32, OutOfMemory> {
        self.charge(Kind::Caps, CAP_BYTES)?;
        self.caps.push(id);
        Ok(self.caps.len() as u32 - 1)
    }

    pub(crate) fn caps(&self) -> &[CapId] {
        &self.caps
    }

    // --- Collection -------------------------------------------------------------

    pub(crate) fn wants_gc(&self) -> bool {
        self.allocated && (self.stress || self.charged[Kind::Objects as usize] > self.next_gc)
    }

    /// Marks everything reachable from `roots` and frees the rest, then
    /// gives back the charge of code nothing holds any more. The mark
    /// stack holds at most one handle per live object, and every object
    /// was charged at least `HEADER` bytes for it.
    pub(crate) fn collect(&mut self, roots: impl IntoIterator<Item = Value>) {
        let mut work: Vec<Handle> = roots
            .into_iter()
            .filter_map(|v| match v {
                Value::Obj(h) => Some(h),
                _ => None,
            })
            .collect();
        let push = |work: &mut Vec<Handle>, v: &Value| {
            if let Value::Obj(h) = v {
                work.push(*h);
            }
        };
        while let Some(h) = work.pop() {
            let Some(slot) = self.slots.get_mut(h.index as usize) else {
                continue;
            };
            if slot.generation != h.generation || slot.marked {
                continue;
            }
            let Some(obj) = slot.obj.as_ref() else {
                continue;
            };
            slot.marked = true;
            match obj {
                Obj::Pair(a, d) => {
                    push(&mut work, a);
                    push(&mut work, d);
                }
                Obj::Str(_) => {}
                Obj::Vector(xs) => xs.iter().for_each(|x| push(&mut work, x)),
                Obj::Map(m) => m.values().for_each(|x| push(&mut work, x)),
                Obj::Closure(_, env) => work.extend(env),
                Obj::Env(xs, parent) => {
                    xs.iter().for_each(|x| push(&mut work, x));
                    work.extend(parent);
                }
            }
        }
        let mut freed = 0;
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.obj.is_none() {
                continue;
            }
            if slot.marked {
                slot.marked = false;
            } else {
                slot.obj = None;
                slot.generation = slot.generation.wrapping_add(1);
                freed += slot.size;
                slot.size = 0;
                self.free.push(index as u32);
            }
        }
        self.refund(Kind::Objects, freed);
        // Code no closure or frame holds any more is gone with them.
        self.code.retain(|(proto, _)| proto.strong_count() > 0);
        self.charged[Kind::Code as usize] = self.code.iter().map(|(_, bytes)| bytes).sum();
        self.allocated = false;
        self.collections += 1;
        self.next_gc = (self.charged[Kind::Objects as usize] * 2).max(MIN_GC);
    }
}

/// The VM's call frames. Pushing one is charged, and this is the only
/// way to add one: it derefs to a slice, which can't grow.
pub(crate) struct Frames<T>(Vec<T>);

impl<T> Frames<T> {
    pub(crate) fn new() -> Frames<T> {
        Frames(Vec::new())
    }

    pub(crate) fn push(&mut self, heap: &mut Heap, frame: T) -> Result<(), OutOfMemory> {
        heap.charge(Kind::Frames, FRAME_BYTES)?;
        self.0.push(frame);
        Ok(())
    }

    pub(crate) fn pop(&mut self, heap: &mut Heap) -> Option<T> {
        let frame = self.0.pop()?;
        heap.refund(Kind::Frames, FRAME_BYTES);
        Some(frame)
    }

    pub(crate) fn truncate(&mut self, heap: &mut Heap, len: usize) {
        let dropped = self.0.len().saturating_sub(len);
        self.0.truncate(len);
        heap.refund(Kind::Frames, dropped * FRAME_BYTES);
    }
}

impl<T> Deref for Frames<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T> DerefMut for Frames<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.0
    }
}

/// Each function in `proto`'s tree, with what it is charged.
fn code_parts(proto: &Rc<Proto>, out: &mut Vec<(Weak<Proto>, usize)>) {
    let own = PROTO_BYTES
        + proto.name.len()
        + proto.code.len() * std::mem::size_of::<Op>()
        + proto.consts.len() * SLOT
        + proto.quotes.iter().map(datum_bytes).sum::<usize>()
        + proto.protos.len() * SLOT;
    out.push((Rc::downgrade(proto), own));
    for inner in &proto.protos {
        code_parts(inner, out);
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
