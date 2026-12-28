//! Strong and weak roots by id (H40 hook HH-1): what a host keeps of the heap outside a scope.
//!
//! ```text
//!  host (Rust memory)          Runtime::host_roots                       heap
//!  GlobalId(i) ───────────────► strong[i] ──── a root of every GC ─────► cell
//!  WeakId(i)   ───────────────► weak[i]   ──── cleared by the GC ┄┄┄┄┄► cell
//!                               dead: [token, ...] ◄── the token of each weak root that the GC cleared
//! ```
//!
//! - A host holds ids, never a Value or an address (H40 rule 3). An id that was dropped gives `None`
//!   or `false`; it can name a later root when its place is given out again, so a host that hands ids
//!   to others adds a generation of its own.
//! - Nothing is made before the first use: no table, no root source. A program with no such host pays
//!   one empty cell in the Runtime.
//! - The weak source allocates nothing on the heap. It runs in every kind of GC and visits each weak
//!   root.
//! - `external` is the part of the heap's external bytes (HH-7) that hosts reported here, so a wrong
//!   count of a host never reaches the assertion of `Heap::remove_external_bytes`.

use core::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use ep9_heap::{Heap, Tracer, WeakVisitor};

use crate::runtime::val;

/// No value: a place of the strong table that is free, a weak root whose cell died.
const EMPTY: u64 = 0;

/// The strong and weak roots of the hosts of one isolate.
#[derive(Default)]
pub(crate) struct HostRoots(OnceCell<Rc<Tables>>);

#[derive(Default)]
struct Tables {
    /// Value bits, or [`EMPTY`] for a free place.
    strong: RefCell<Vec<u64>>,
    strong_free: RefCell<Vec<u32>>,
    weak: RefCell<Vec<Weak>>,
    weak_free: RefCell<Vec<u32>>,
    /// The tokens of the weak roots that GCs cleared, oldest first.
    dead: RefCell<Vec<u64>>,
    /// The external bytes that hosts reported (`Cx::add_external_bytes`).
    external: Cell<usize>,
}

struct Weak {
    /// Value bits, or [`EMPTY`]: the cell died, or the place is free.
    bits: u64,
    /// What the dead list gets when the cell dies; 0: nothing.
    token: u64,
    used: bool,
}

impl Tables {
    fn trace(&self, t: &mut Tracer<'_>) {
        for &b in self.strong.borrow().iter() {
            if b != EMPTY {
                t.visit_bits(b);
            }
        }
    }

    fn scan(&self, w: &WeakVisitor<'_>) {
        for e in self.weak.borrow_mut().iter_mut() {
            if e.bits != EMPTY && !w.is_live(val(e.bits)) {
                e.bits = EMPTY;
                if e.token != 0 {
                    self.dead.borrow_mut().push(e.token);
                }
            }
        }
    }
}

impl HostRoots {
    /// True if no host root has been created yet (`snapshot/write.rs`).
    pub(crate) fn is_new(&self) -> bool {
        self.0.get().is_none()
    }

    /// The tables, made and put on the heap's lists at the first use.
    fn tables(&self, heap: &Heap) -> &Tables {
        self.0.get_or_init(|| {
            let tables = Rc::new(Tables::default());
            let t = Rc::clone(&tables);
            heap.add_root_source(move |tracer| t.trace(tracer));
            let t = Rc::clone(&tables);
            heap.add_weak_source(move |w| t.scan(w));
            tables
        })
    }

    /// A strong root for the Value `bits`. Not a GC point.
    pub(crate) fn add(&self, heap: &Heap, bits: u64) -> u32 {
        let t = self.tables(heap);
        let mut strong = t.strong.borrow_mut();
        if let Some(i) = t.strong_free.borrow_mut().pop() {
            strong[i as usize] = bits;
            return i;
        }
        strong.push(bits);
        place(strong.len())
    }

    pub(crate) fn get(&self, i: u32) -> Option<u64> {
        let b = *self.0.get()?.strong.borrow().get(i as usize)?;
        (b != EMPTY).then_some(b)
    }

    pub(crate) fn set(&self, i: u32, bits: u64) -> bool {
        self.replace(i, bits).is_some()
    }

    pub(crate) fn remove(&self, i: u32) -> bool {
        let done = self.replace(i, EMPTY).is_some();
        if done && let Some(t) = self.0.get() {
            t.strong_free.borrow_mut().push(i);
        }
        done
    }

    /// Puts `bits` in the used place `i`: what was there, or `None` and nothing changed.
    fn replace(&self, i: u32, bits: u64) -> Option<u64> {
        let mut strong = self.0.get()?.strong.borrow_mut();
        let b = strong.get_mut(i as usize).filter(|b| **b != EMPTY)?;
        Some(core::mem::replace(b, bits))
    }

    /// A weak root for the Value `bits`. Not a GC point.
    pub(crate) fn add_weak(&self, heap: &Heap, bits: u64, token: u64) -> u32 {
        let t = self.tables(heap);
        let mut weak = t.weak.borrow_mut();
        let e = Weak {
            bits,
            token,
            used: true,
        };
        if let Some(i) = t.weak_free.borrow_mut().pop() {
            weak[i as usize] = e;
            return i;
        }
        weak.push(e);
        place(weak.len())
    }

    pub(crate) fn get_weak(&self, i: u32) -> Option<u64> {
        let b = self.0.get()?.weak.borrow().get(i as usize)?.bits;
        (b != EMPTY).then_some(b)
    }

    pub(crate) fn remove_weak(&self, i: u32) -> bool {
        let Some(t) = self.0.get() else { return false };
        let mut weak = t.weak.borrow_mut();
        let Some(e) = weak.get_mut(i as usize).filter(|e| e.used) else {
            return false;
        };
        *e = Weak {
            bits: EMPTY,
            token: 0,
            used: false,
        };
        t.weak_free.borrow_mut().push(i);
        true
    }

    /// The number of tokens in the dead list.
    pub(crate) fn dead_count(&self) -> usize {
        self.0.get().map_or(0, |t| t.dead.borrow().len())
    }

    /// Moves the dead list to the end of `out`.
    pub(crate) fn take_dead(&self, out: &mut Vec<u64>) {
        if let Some(t) = self.0.get() {
            out.append(&mut t.dead.borrow_mut());
        }
    }

    /// Reports `n` more external bytes to the heap: false if the count would overflow. GC point; no
    /// borrow of the tables is held.
    pub(crate) fn add_external(&self, heap: &Heap, n: usize) -> bool {
        let t = self.tables(heap);
        if heap.add_external_bytes(n).is_err() {
            return false;
        }
        // No overflow: the sum is a part of the sum of the heap.
        t.external.set(t.external.get() + n);
        true
    }

    /// Takes back `n` of the bytes that [`HostRoots::add_external`] reported, at most all of them.
    pub(crate) fn remove_external(&self, heap: &Heap, n: usize) {
        if let Some(t) = self.0.get() {
            let n = n.min(t.external.get());
            t.external.set(t.external.get() - n);
            heap.remove_external_bytes(n);
        }
    }
}

/// The index of the last place of a table of `len` places. More than 2^32 roots need 32 GiB of table,
/// which no host reaches before the system refuses the memory.
fn place(len: usize) -> u32 {
    u32::try_from(len - 1).expect("fewer than 2^32 roots")
}
