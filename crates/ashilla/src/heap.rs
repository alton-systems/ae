// SPDX-License-Identifier: MPL-2.0

//! The heap, and the one gate to the memory budget.
//!
//! Everything an engine keeps that grows with what its package does is
//! charged by one private function, [`Meter::charge`], before it is
//! allocated:
//!
//! - objects: pairs, strings, vectors, maps, closures, upvalues, and
//!   the entries a map grows by;
//! - symbols, names included, and the aliases macro expansion makes;
//! - compiled code, for as long as anything holds it;
//! - call frames;
//! - the capability list;
//! - working memory: the VM's value stack, its `try` records and its
//!   tables of globals, the compiler's output and every list of data
//!   it reads or expands, and the temporaries builtins work with.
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
//! - working memory is a [`Buf`] or a [`Text`]: a vector or a string
//!   whose storage is private, which charges before it grows and gives
//!   the charge back when it is dropped. It derefs to a slice, which
//!   can't grow. The VM's stacks and globals, the compiler's code and a
//!   datum's items are typed as one, so none of them can be a plain
//!   `Vec`;
//! - a compiled function ([`Proto`]) holds a [`Charge`] for its fixed
//!   part, which only this module makes;
//! - the symbol table, the capability list and the meter are private,
//!   and [`Frames`] is the only way to push a frame;
//! - what an object is charged is computed here, from what is stored.
//!   A caller can't choose the amount.
//!
//! What this can't close is a builtin's own Rust code: nothing in the
//! type system stops a function from calling `Vec::new()`. The builtins
//! take their temporaries from here (`Heap::buf`, `Heap::text`).
//! `tests/working_memory.rs` holds them to it by reading their source
//! for plain vectors and strings, and `tests/real_heap_peak.rs`
//! measures the real heap at its peak while they work.
//!
//! What is bounded by what it comes from, rather than charged: the
//! table of global slots and the module's macro names (one entry per
//! symbol, covered by [`SYM_BYTES`]); the compiler's scopes and pattern
//! bindings (one entry per datum, and data is charged); the collector's
//! mark stack (see [`Heap::collect`]); messages, which are cut short.
//!
//! Objects live in slots, reached by handles, and are collected by mark
//! and sweep. No reference counting, so cycles are collected like
//! anything else, and no `unsafe`: a handle is an index and a
//! generation, checked on every access.

use std::cell::Cell;
use std::collections::HashMap;
use std::mem::size_of;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

use crate::compile::Proto;
use crate::host::CapId;
use crate::reader::Datum;
use crate::value::{Key, Obj, Upval, Value};

/// Charged per object, on top of its payload: the slot, the object's
/// tag and its allocation.
pub(crate) const HEADER: usize = 64;
/// Charged per value in a vector, or per upvalue in a closure.
pub(crate) const SLOT: usize = 16;
/// Charged per entry in a map, on top of a string key's bytes.
pub(crate) const ENTRY: usize = 64;
/// Charged per call frame.
pub(crate) const FRAME_BYTES: usize = 128;
/// Charged per entry in the capability list.
pub(crate) const CAP_BYTES: usize = 64;
/// Charged per compiled function, besides its name and the buffers
/// that hold its code, constants and quoted data.
pub(crate) const PROTO_BYTES: usize = 128;
/// Charged per symbol, besides its name. It covers the symbol's entries
/// in the table of global slots and in a module's macros too: those are
/// only ever made for a symbol, and at most one per symbol and version.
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

/// Compiled code the heap has admitted. Only the heap makes one
/// ([`Heap::admit`]); a closure and a frame hold this, never a bare
/// `Proto`. A `Proto` is charged as it is built: its code, constants,
/// quoted data and inner functions are [`Buf`]s, and its fixed part is
/// a [`Charge`], all given back when the last holder lets go.
#[derive(Clone)]
pub(crate) struct Code(Rc<Proto>);

impl Deref for Code {
    type Target = Proto;
    fn deref(&self) -> &Proto {
        &self.0
    }
}

impl Code {
    /// The function compiled inside this one at `i`.
    pub(crate) fn inner(&self, i: usize) -> Option<Code> {
        self.0.protos.get(i).map(|p| Code(p.clone()))
    }
}

/// What a charge is for, so that each kind can be given back.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Objects,
    Frames,
    Symbols,
    Code,
    Caps,
    /// Working memory: the VM's stacks and globals, the compiler's,
    /// builtins' temporaries.
    Work,
}

const KINDS: usize = 6;

/// The budget and what is charged against it. The heap holds it, and
/// so does every [`Buf`], [`Text`] and [`Charge`], so that dropping one
/// gives its charge back without reaching the heap.
struct Meter {
    limit: Cell<usize>,
    charged: [Cell<usize>; KINDS],
    /// The sum of `charged`, kept as it changes.
    total: Cell<usize>,
}

impl Meter {
    fn total(&self) -> usize {
        self.total.get()
    }

    // --- The gate ---------------------------------------------------------

    /// Charges `bytes` against the budget, or refuses without charging
    /// anything. Every allocation that grows with what a package does
    /// is preceded by one call to this, and nothing outside this module
    /// can add to what is charged.
    fn charge(&self, kind: Kind, bytes: usize) -> Result<(), OutOfMemory> {
        let total = self.total().checked_add(bytes).ok_or(OutOfMemory)?;
        if total > self.limit.get() {
            return Err(OutOfMemory);
        }
        let c = &self.charged[kind as usize];
        c.set(c.get() + bytes);
        self.total.set(total);
        Ok(())
    }

    fn refund(&self, kind: Kind, bytes: usize) {
        let c = &self.charged[kind as usize];
        let bytes = bytes.min(c.get());
        c.set(c.get() - bytes);
        self.total.set(self.total.get() - bytes);
    }
}

/// A fixed amount charged for as long as this lives: a compiled
/// function's own part. Only the heap makes one.
pub(crate) struct Charge {
    kind: Kind,
    bytes: usize,
    meter: Rc<Meter>,
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.meter.refund(self.kind, self.bytes);
    }
}

/// A vector whose storage is charged before it grows and given back
/// when it is dropped: working memory. What is charged is its
/// capacity, which is what the allocator holds. Only the heap makes an
/// empty one; it derefs to a slice, and grows only through the methods
/// here, each of which charges first.
pub(crate) struct Buf<T> {
    items: Vec<T>,
    /// The capacity charged for. The `Vec` may hold a little more.
    cap: usize,
    meter: Rc<Meter>,
}

impl<T> Buf<T> {
    fn bytes(n: usize) -> usize {
        n.saturating_mul(size_of::<T>())
    }

    /// Makes room for `more` items, charging for it. Grows by doubling
    /// when that fits, and by exactly what is asked when only that does.
    pub(crate) fn reserve(&mut self, more: usize) -> Result<(), OutOfMemory> {
        let need = self.items.len().checked_add(more).ok_or(OutOfMemory)?;
        if need <= self.cap {
            return Ok(());
        }
        let doubled = need.max(self.cap.saturating_mul(2)).max(4);
        let cap = if self
            .meter
            .charge(Kind::Work, Self::bytes(doubled - self.cap))
            .is_ok()
        {
            doubled
        } else {
            self.meter
                .charge(Kind::Work, Self::bytes(need - self.cap))?;
            need
        };
        self.items.reserve_exact(cap - self.items.len());
        self.cap = cap;
        Ok(())
    }

    #[inline]
    pub(crate) fn push(&mut self, x: T) -> Result<(), OutOfMemory> {
        if self.items.len() == self.cap {
            self.reserve(1)?;
        }
        self.items.push(x);
        Ok(())
    }

    pub(crate) fn insert(&mut self, i: usize, x: T) -> Result<(), OutOfMemory> {
        self.reserve(1)?;
        self.items.insert(i, x);
        Ok(())
    }

    pub(crate) fn pop(&mut self) -> Option<T> {
        self.items.pop()
    }

    /// Shortens it. The storage, and its charge, stay for reuse.
    pub(crate) fn truncate(&mut self, len: usize) {
        self.items.truncate(len);
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
    }

    /// Gives back storage past `keep` items (or past what it holds).
    pub(crate) fn shrink(&mut self, keep: usize) {
        let cap = keep.max(self.items.len());
        if cap < self.cap {
            self.items.shrink_to(cap);
            self.meter.refund(Kind::Work, Self::bytes(self.cap - cap));
            self.cap = cap;
        }
    }

    /// Removes and yields every item, keeping the storage.
    pub(crate) fn drain(&mut self) -> std::vec::Drain<'_, T> {
        self.items.drain(..)
    }
}

impl<T: Clone> Buf<T> {
    pub(crate) fn extend_from_slice(&mut self, xs: &[T]) -> Result<(), OutOfMemory> {
        self.reserve(xs.len())?;
        self.items.extend_from_slice(xs);
        Ok(())
    }

    pub(crate) fn resize(&mut self, len: usize, fill: T) -> Result<(), OutOfMemory> {
        self.reserve(len.saturating_sub(self.items.len()))?;
        self.items.resize(len, fill);
        Ok(())
    }

    /// A copy, charged like the original.
    pub(crate) fn try_clone(&self) -> Result<Buf<T>, OutOfMemory> {
        let mut copy = Buf {
            items: Vec::new(),
            cap: 0,
            meter: self.meter.clone(),
        };
        copy.extend_from_slice(&self.items)?;
        Ok(copy)
    }
}

impl<T> Deref for Buf<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.items
    }
}

impl<T> DerefMut for Buf<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.items
    }
}

impl<T> Drop for Buf<T> {
    fn drop(&mut self) {
        self.meter.refund(Kind::Work, Self::bytes(self.cap));
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for Buf<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.items.fmt(f)
    }
}

/// A string being built, charged like a [`Buf`]. [`Heap::string_from`]
/// makes it a string object.
pub(crate) struct Text {
    s: String,
    cap: usize,
    meter: Rc<Meter>,
}

impl Text {
    pub(crate) fn push_str(&mut self, x: &str) -> Result<(), OutOfMemory> {
        let need = self.s.len().checked_add(x.len()).ok_or(OutOfMemory)?;
        if need > self.cap {
            let doubled = need.max(self.cap.saturating_mul(2)).max(16);
            let cap = if self.meter.charge(Kind::Work, doubled - self.cap).is_ok() {
                doubled
            } else {
                self.meter.charge(Kind::Work, need - self.cap)?;
                need
            };
            self.s.reserve_exact(cap - self.s.len());
            self.cap = cap;
        }
        self.s.push_str(x);
        Ok(())
    }

    pub(crate) fn push(&mut self, c: char) -> Result<(), OutOfMemory> {
        self.push_str(c.encode_utf8(&mut [0; 4]))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.s
    }
}

/// For `write!`: an error is the budget refusing the text.
impl std::fmt::Write for Text {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.push_str(s).map_err(|_| std::fmt::Error)
    }
}

impl Drop for Text {
    fn drop(&mut self) {
        self.meter.refund(Kind::Work, self.cap);
    }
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
    /// The budget, and what is charged against it, by `Kind`.
    meter: Rc<Meter>,
    symbols: Symbols,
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
            meter: Rc::new(Meter {
                limit: Cell::new(limit),
                charged: Default::default(),
                total: Cell::new(0),
            }),
            symbols: Symbols::default(),
            caps: Vec::new(),
            next_gc: MIN_GC,
            allocated: false,
            stress: false,
            collections: 0,
        }
    }

    fn charge(&self, kind: Kind, bytes: usize) -> Result<(), OutOfMemory> {
        self.meter.charge(kind, bytes)
    }

    fn refund(&self, kind: Kind, bytes: usize) {
        self.meter.refund(kind, bytes)
    }

    // --- The budget ---------------------------------------------------------

    pub(crate) fn limit(&self) -> usize {
        self.meter.limit.get()
    }

    pub(crate) fn set_limit(&mut self, limit: usize) {
        self.meter.limit.set(limit);
    }

    pub(crate) fn total(&self) -> usize {
        self.meter.total()
    }

    /// Whether `bytes` more would fit. A question: it charges nothing.
    pub(crate) fn fits(&self, bytes: usize) -> bool {
        self.total()
            .checked_add(bytes)
            .is_some_and(|t| t <= self.limit())
    }

    pub(crate) fn room(&self) -> usize {
        self.limit().saturating_sub(self.total())
    }

    pub(crate) fn objects(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    // --- Working memory -----------------------------------------------------

    /// An empty buffer of working memory. It charges as it grows.
    pub(crate) fn buf<T>(&self) -> Buf<T> {
        Buf {
            items: Vec::new(),
            cap: 0,
            meter: self.meter.clone(),
        }
    }

    /// An empty string being built. It charges as it grows.
    pub(crate) fn text(&self) -> Text {
        Text {
            s: String::new(),
            cap: 0,
            meter: self.meter.clone(),
        }
    }

    /// The charge for one compiled function's own part: its record and
    /// its name.
    pub(crate) fn function_charge(&self, name: &str) -> Result<Charge, OutOfMemory> {
        let bytes = PROTO_BYTES.checked_add(name.len()).ok_or(OutOfMemory)?;
        self.charge(Kind::Code, bytes)?;
        Ok(Charge {
            kind: Kind::Code,
            bytes,
            meter: self.meter.clone(),
        })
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

    /// A string. Given a `&str`, the text is copied only once it is
    /// charged; given an `Rc<str>`, it is shared.
    pub(crate) fn string<S>(&mut self, text: S) -> Result<Handle, OutOfMemory>
    where
        S: AsRef<str> + Into<Rc<str>>,
    {
        let size = HEADER.checked_add(text.as_ref().len()).ok_or(OutOfMemory)?;
        self.object(size, || Obj::Str(text.into()))
    }

    /// A string object of the text built in `text`.
    pub(crate) fn string_from(&mut self, text: Text) -> Result<Handle, OutOfMemory> {
        self.string(text.as_str())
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

    /// A closure of `code` over `upvals`.
    pub(crate) fn closure(&mut self, code: Code, upvals: &[Handle]) -> Result<Handle, OutOfMemory> {
        let size = SLOT
            .checked_mul(upvals.len())
            .and_then(|b| b.checked_add(HEADER))
            .ok_or(OutOfMemory)?;
        self.object(size, || Obj::Closure(code, upvals.into()))
    }

    /// An upvalue open on stack slot `index`.
    pub(crate) fn upval(&mut self, index: u32) -> Result<Handle, OutOfMemory> {
        self.object(HEADER, || Obj::Upval(Upval::Open(index)))
    }

    /// Sets an upvalue's state in place: closes it, or sets the value
    /// of a closed one. Whether it was an upvalue.
    pub(crate) fn set_upval(&mut self, h: Handle, state: Upval) -> bool {
        match self.get_mut(h).and_then(|s| s.obj.as_mut()) {
            Some(Obj::Upval(u)) => {
                *u = state;
                true
            }
            _ => false,
        }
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

    /// Sets item `i` of a vector, in place. Whether there was one.
    pub(crate) fn set_item(&mut self, h: Handle, i: usize, v: Value) -> bool {
        match self.get_mut(h).and_then(|s| s.obj.as_mut()) {
            Some(Obj::Vector(xs)) => match xs.get_mut(i) {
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

    /// Admits compiled code. It was charged as it was built (see
    /// [`Code`]), so this only marks it as code that may run.
    pub(crate) fn admit(&self, proto: Rc<Proto>) -> Code {
        Code(proto)
    }

    /// The shared name of a symbol, to keep without copying it.
    pub(crate) fn name_rc(&self, s: Sym) -> Rc<str> {
        self.symbols.names[s.0 as usize].clone()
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
        self.allocated && (self.stress || self.objects_charged() > self.next_gc)
    }

    fn objects_charged(&self) -> usize {
        self.meter.charged[Kind::Objects as usize].get()
    }

    /// Marks everything reachable from `roots` and frees the rest. The
    /// collector can't refuse to run, so its mark stack is not charged;
    /// it holds at most one handle (8 bytes) per root and per reference
    /// it follows, and each of those was charged at least 16 bytes
    /// where it is stored (a `SLOT` in an object, a value in a `Buf`).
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
                Obj::Closure(_, upvals) => work.extend(upvals.iter()),
                // An open upvalue's variable is on the stack, a root.
                Obj::Upval(Upval::Open(_)) => {}
                Obj::Upval(Upval::Closed(v)) => push(&mut work, v),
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
        // Code no closure holds any more was dropped with its closure,
        // and gave its charge back then.
        self.refund(Kind::Objects, freed);
        self.allocated = false;
        self.collections += 1;
        self.next_gc = (self.objects_charged() * 2).max(MIN_GC);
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
