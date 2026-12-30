//! HOST-ROOTS (H20 part 2; H40 HH-1 and HH-7): what a host keeps of the heap outside a call, by id, and
//! the bytes outside the heap that it reports.
//!
//! ```text
//! Cx::new_global, global_value, set_global_value, drop_global   a strong root
//! Cx::new_weak, weak_value, drop_weak                           a weak root
//! Cx::dead_weak_count, take_dead_weaks                          the tokens of the weak roots that died
//! Cx::add_external_bytes, remove_external_bytes                 memory that cells keep alive outside
//! ```
//!
//! An id is a number: a host may keep it anywhere (H40 rule 3), and it says nothing about an address
//! (H12). It belongs to its isolate. After the drop the number can name a later root, so a host that
//! gives ids to others adds a generation.

use super::{Cx, Local};

/// A strong root of an isolate ([`Cx::new_global`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct GlobalId(u32);

/// A weak root of an isolate ([`Cx::new_weak`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct WeakId(u32);

impl<'s> Cx<'s> {
    /// A strong root for `v`: it stays alive until [`Cx::drop_global`]. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (strong, weak) = (cx.new_object(), cx.new_object());
    ///     let g = cx.new_global(strong);
    ///     let w = cx.new_weak(weak, 7);
    ///     assert!(cx.global_value(g).is_some_and(|v| v.is_same_bits(&strong)));
    ///     assert!(cx.weak_value(w).is_some_and(|v| v.is_same_bits(&weak)));
    ///     assert!(cx.drop_global(g) && !cx.drop_global(g) && cx.global_value(g).is_none());
    ///     assert!(cx.drop_weak(w) && !cx.drop_weak(w) && cx.weak_value(w).is_none());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn new_global(&mut self, v: impl Into<Local<'s>>) -> GlobalId {
        let rt = self.rt();
        GlobalId(rt.host_roots.add(&rt.heap, v.into().bits()))
    }

    /// The value of the strong root `g`; `None`: `g` is no root (any more).
    #[inline]
    pub fn global_value(&self, g: GlobalId) -> Option<Local<'s>> {
        self.rt().host_roots.get(g.0).map(Self::local)
    }

    /// Gives the strong root `g` the value `v`: false, and nothing changed, if `g` is no root. Not a
    /// GC point.
    pub fn set_global_value(&mut self, g: GlobalId, v: impl Into<Local<'s>>) -> bool {
        self.rt().host_roots.set(g.0, v.into().bits())
    }

    /// Ends the strong root `g`: false if it is none. Not a GC point.
    pub fn drop_global(&mut self, g: GlobalId) -> bool {
        self.rt().host_roots.remove(g.0)
    }

    /// A weak root for `v`: it keeps nothing alive. `token` comes out of [`Cx::take_dead_weaks`] once,
    /// after the GC that found the cell dead; 0: no notice. A value that is no cell never dies. Not a
    /// GC point.
    pub fn new_weak(&mut self, v: impl Into<Local<'s>>, token: u64) -> WeakId {
        let rt = self.rt();
        WeakId(rt.host_roots.add_weak(&rt.heap, v.into().bits(), token))
    }

    /// The value of the weak root `w`; `None`: its cell died, or `w` is no root (any more).
    #[inline]
    pub fn weak_value(&self, w: WeakId) -> Option<Local<'s>> {
        self.rt().host_roots.get_weak(w.0).map(Self::local)
    }

    /// Ends the weak root `w`: false if it is none. A token that is in the dead list already stays
    /// there. Not a GC point.
    pub fn drop_weak(&mut self, w: WeakId) -> bool {
        self.rt().host_roots.remove_weak(w.0)
    }

    /// How many tokens [`Cx::take_dead_weaks`] would give.
    #[inline]
    pub fn dead_weak_count(&self) -> usize {
        self.rt().host_roots.dead_count()
    }

    /// Moves the tokens of the weak roots that GCs cleared to the end of `out`, in the order in which
    /// the GCs found them. Their ids stay roots with no value until [`Cx::drop_weak`].
    pub fn take_dead_weaks(&mut self, out: &mut Vec<u64>) {
        self.rt().host_roots.take_dead(out);
    }

    /// Reports `n` more bytes outside the heap that cells keep alive, so the next GC comes earlier.
    /// False, and nothing changed, if the count would overflow. GC point.
    pub fn add_external_bytes(&mut self, n: usize) -> bool {
        let rt = self.rt();
        rt.host_roots.add_external(&rt.heap, n)
    }

    /// Takes back `n` bytes of [`Cx::add_external_bytes`]; more than hosts reported there counts as all
    /// of them.
    pub fn remove_external_bytes(&mut self, n: usize) {
        let rt = self.rt();
        rt.host_roots.remove_external(&rt.heap, n);
    }
}
