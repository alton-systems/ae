//! The heap: objects in slots, reached by handles, collected by mark
//! and sweep. No reference counting, so cycles are collected like
//! anything else, and no `unsafe`: a handle is an index and a
//! generation, checked on every access.
//!
//! Every byte is charged before it is allocated. `fits` says whether a
//! request stays within the budget; the VM calls `collect` and asks
//! again before it gives up with "out of memory".

use crate::value::{Handle, Obj, Value};

/// Charged per object, on top of its payload: the slot, the object's
/// tag and its allocation.
pub(crate) const HEADER: usize = 64;
/// Charged per value in a vector or an environment.
pub(crate) const SLOT: usize = 16;
/// Charged per entry in a map, on top of a string key's bytes.
pub(crate) const ENTRY: usize = 64;
/// The collector doesn't run before this much is allocated.
const MIN_GC: usize = 1 << 20;

struct Slot {
    generation: u32,
    size: usize,
    marked: bool,
    obj: Option<Obj>,
}

pub(crate) struct Heap {
    slots: Vec<Slot>,
    free: Vec<u32>,
    /// Bytes charged by live objects.
    used: usize,
    /// Bytes charged by the VM's call stack.
    pub(crate) stack: usize,
    /// Bytes charged by the symbol table and the capability list.
    pub(crate) other: usize,
    limit: usize,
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
            used: 0,
            stack: 0,
            other: 0,
            limit,
            next_gc: MIN_GC,
            allocated: false,
            stress: false,
            collections: 0,
        }
    }

    pub(crate) fn limit(&self) -> usize {
        self.limit
    }

    pub(crate) fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
    }

    pub(crate) fn total(&self) -> usize {
        self.used + self.stack + self.other
    }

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

    /// Stores `obj`. The caller has checked that its size `fits`.
    pub(crate) fn alloc(&mut self, obj: Obj) -> Handle {
        let size = obj.size();
        self.used += size;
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

    pub(crate) fn get(&self, h: Handle) -> Option<&Obj> {
        let slot = self.slots.get(h.index as usize)?;
        if slot.generation != h.generation {
            return None;
        }
        slot.obj.as_ref()
    }

    pub(crate) fn get_mut(&mut self, h: Handle) -> Option<&mut Obj> {
        let slot = self.slots.get_mut(h.index as usize)?;
        if slot.generation != h.generation {
            return None;
        }
        slot.obj.as_mut()
    }

    /// An object grew in place (a map entry): charge it.
    pub(crate) fn grow(&mut self, h: Handle, bytes: usize) {
        if let Some(slot) = self.slots.get_mut(h.index as usize) {
            slot.size += bytes;
            self.used += bytes;
        }
    }

    pub(crate) fn shrink(&mut self, h: Handle, bytes: usize) {
        if let Some(slot) = self.slots.get_mut(h.index as usize) {
            let bytes = bytes.min(slot.size);
            slot.size -= bytes;
            self.used -= bytes;
        }
    }

    pub(crate) fn wants_gc(&self) -> bool {
        self.allocated && (self.stress || self.used > self.next_gc)
    }

    /// Marks everything reachable from `roots` and frees the rest.
    /// The mark stack holds at most one handle per live object, and
    /// every object was charged at least `HEADER` bytes for it.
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
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.obj.is_none() {
                continue;
            }
            if slot.marked {
                slot.marked = false;
            } else {
                slot.obj = None;
                slot.generation = slot.generation.wrapping_add(1);
                self.used -= slot.size;
                slot.size = 0;
                self.free.push(index as u32);
            }
        }
        self.allocated = false;
        self.collections += 1;
        self.next_gc = (self.used * 2).max(MIN_GC);
    }
}
