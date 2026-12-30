//! ARRAY-DENSE-COPY for a whole result: `concat`, `slice` and the removed elements of `splice`
//! make their new Array from the stores of their sources, with no Array that grows.
//!
//! ```text
//!  Cx::dense_concat(o, items)       concat steps 2-7
//!  Cx::dense_slice(o, from, count)  slice steps 10-14, splice steps 12-15 (also of an arguments object)
//!  Cx::dense_flat(o, depth)         flat steps 5-6
//!  Cx::dense_rebuild(o, head, items, tail, turn)
//!                                   the new Array of toReversed, toSpliced, with and Array.from
//!    Plan      one walk over the sources: the guards, the `length`, the kind, the room
//!    planned   the interrupt units of the loop come off first, with their polls; after a poll
//!              the plan is made again
//!    build     one elements cell, one block copy per source (`Fill`), then the Array
//! ```
//!
//! | Rule | Why the result is that of the spec steps |
//! |---|---|
//! | the species of `o` is %Array% of this realm (`Cx::array_species_is_intrinsic`) | ArraySpeciesCreate reads nothing that JS can see and gives a new Array |
//! | an item that is an Object is a plain Array, or no Array and no exotic object (nor is a prototype of it), and no `Symbol.isConcatSpreadable` is on it or above it | IsConcatSpreadable runs no JS; it is true for the Array and false for the other |
//! | each source has a dense store | each of its elements is an own data property: HasProperty and Get run no JS |
//! | a hole is copied as a hole only while no prototype of an Array has an index key | HasProperty of a hole is false, so the spec loop makes no property there either |
//! | `dense_rebuild` writes undefined for a hole, under the same condition | these builtins make a property for each index, and the Get of a hole gives undefined |
//! | `dense_flat`: the elements of `o` before a hole, a Proxy, or an Array that has one of them in it | `flat` leaves holes out, and IsArray of a Proxy is that of its target; the length of an Array is its own. The builtin goes on with the steps from the first element that is not in the result: no JS ran before it |
//! | the kind is the join of the kinds of the sources, not of the values | nothing can see the kind: a more general one holds the same values |
//! | the units come off before anything is made | nothing is visible before the last poll: a poll that stops the isolate leaves no trace, and a change at a poll is a change before the first read |
//!
//! `None`: a guard fails, nothing changed, and the builtin runs the spec steps.

use super::*;
use crate::abi::Args;
use crate::elements::kind as ek;
use crate::exotic;
use crate::symbol::WellKnownSymbol;

/// What the walk over the sources finds.
#[derive(Clone, Copy)]
struct Plan {
    /// The `length` of the result.
    len: u64,
    /// The elements that the new cell has room for: the holes at the end need none.
    room: u64,
    /// The interrupt units: one per index of a source.
    units: u64,
    /// The elements kind of the result.
    kind: u8,
}

impl Plan {
    const EMPTY: Plan = Plan {
        len: 0,
        room: 0,
        units: 0,
        kind: ek::PACKED_INT32,
    };

    /// Whether the result is not past the dense limit of its kind.
    fn is_dense(&self) -> bool {
        self.len <= u64::from(object::dense_limit(0, elements::is_holey(self.kind)))
    }

    /// The `n` indices from `from` on of the Array `a` come next. `None`: its store is not dense,
    /// a hole may show a value of a prototype, or the holes in the middle would take much room.
    /// `a` has the prototype %Array.prototype% of this realm. Not a GC point.
    #[inline(always)]
    fn indices(&mut self, rt: &Runtime, a: u64, from: u64, n: u64) -> Option<()> {
        if n == 0 {
            return Some(());
        }
        let store = Store::of(a)?;
        let mut kind = elements::kind_of(a);
        let end = from.checked_add(n)?;
        let mut there = n;
        if end > u64::from(store.end) {
            kind |= ek::HOLEY_BIT;
            there = u64::from(store.end).saturating_sub(from);
        }
        if kind & ek::HOLEY_BIT != 0
            && shape::proto_index_keys(rt)
            && !shape::read_ends_at(rt, rt.root(Root::ArrayPrototype))
        {
            return None;
        }
        if there > 0 {
            // The holes since the last element of the result are in the middle now.
            if self.len - self.room > u64::from(elements::ARRAY_GAP) {
                return None;
            }
            self.room = self.len + there;
        }
        self.len += n;
        self.units += n;
        self.kind = elements::join(self.kind, kind);
        Some(())
    }

    /// The Value `v` comes next. `None` as in [`Plan::indices`].
    #[inline(always)]
    fn value(&mut self, v: u64) -> Option<()> {
        if self.len - self.room > u64::from(elements::ARRAY_GAP) {
            return None;
        }
        self.len += 1;
        self.room = self.len;
        self.kind = elements::join(self.kind, elements::value_kind(v));
        Some(())
    }
}

/// The levels of Arrays in Arrays that [`Cx::dense_flat`] opens, and the elements that its plan reads one by one: an
/// Array that is in itself has no end.
const FLAT_LEVELS: u32 = 32;
const FLAT_READS: u64 = 1 << 20;

/// The most places that [`Cx::dense_flat`] leaves free for the elements that the steps find.
const FLAT_SPARE: u64 = 256;

/// Whether an element of the Array whose store is `s` can be an Array that `flat` opens.
#[inline(always)]
fn may_hold_arrays(s: &Store, depth: u32) -> bool {
    depth > 0 && !s.ints && !s.doubles
}

impl Plan {
    /// The elements of the Array `a` come next, as FlattenIntoArray (§23.1.3.13.1) with `depth` puts them. `None`:
    /// a hole, a Proxy, more than `levels` levels, or as in [`Plan::indices`]. Not a GC point.
    fn flat(&mut self, rt: &Runtime, a: u64, depth: u32, levels: u32) -> Option<()> {
        let store = Store::of(a)?;
        let n = object::array_len(a);
        if store.end < n || store.full(0, n) < n {
            return None;
        }
        if !may_hold_arrays(&store, depth) {
            return self.indices(rt, a, 0, u64::from(n));
        }
        self.units += u64::from(n);
        if levels == 0 || self.units > FLAT_READS {
            return None;
        }
        for w in store.words(0, n) {
            self.flat_value(rt, w.bits(), depth, levels)?;
        }
        Some(())
    }

    /// The element `v` of an Array comes next, with its elements if [`Plan::flat`] with `depth` opens it.
    #[inline(always)]
    fn flat_value(&mut self, rt: &Runtime, v: u64, depth: u32, levels: u32) -> Option<()> {
        if !kinds::is_object(v) {
            self.value(v)
        } else if kinds::is_array(v) {
            self.flat(rt, v, depth - 1, levels - 1)
        } else if exotic::is_routed(kinds::cell_kind(v)) {
            None
        } else {
            self.value(v)
        }
    }

    /// [`Plan::flat`] of the Array `a` that `flat` is called on, as far as it goes: how many of its elements are in
    /// the plan. The one after them is a hole or an element that [`Plan::flat_value`] gives up. `None`: no plan.
    fn flat_front(&mut self, rt: &Runtime, a: u64, depth: u32) -> Option<u32> {
        let store = Store::of(a)?;
        let n = store.full(0, store.end.min(object::array_len(a)));
        if !may_hold_arrays(&store, depth) {
            self.indices(rt, a, 0, u64::from(n))?;
            return Some(n);
        }
        if u64::from(n) > FLAT_READS {
            return None;
        }
        for (i, w) in (0..).zip(store.words(0, n)) {
            let v = w.bits();
            // (only an Array can go in in part)
            let before = kinds::is_array(v).then_some(*self);
            if self.flat_value(rt, v, depth, FLAT_LEVELS).is_none() {
                *self = before.unwrap_or(*self);
                self.units += u64::from(i);
                return Some(i);
            }
        }
        self.units += u64::from(n);
        Some(n)
    }
}

impl Fill {
    /// The first `n` elements of the Array `a` as [`Plan::flat`] counted them.
    fn flat(&mut self, a: u64, n: u32, depth: u32, room: u32) {
        let store = Store::of(a).expect("a dense Array");
        if !may_hold_arrays(&store, depth) {
            return self.indices(a, 0, n, room);
        }
        for w in store.words(0, n) {
            let v = w.bits();
            if kinds::is_array(v) {
                self.flat(v, object::array_len(v), depth - 1, room);
            } else {
                self.put(v);
            }
        }
    }
}

/// What an item of `concat` is.
enum Item {
    /// An Array whose elements go into the result.
    Spread,
    /// One element.
    One,
}

/// IsConcatSpreadable(`v`) with no JS run (the table of the module). `None`: not known.
#[inline(always)]
fn item(cx: &Cx<'_>, v: u64) -> Option<Item> {
    if !kinds::is_object(v) {
        return Some(Item::One);
    }
    if cx.is_plain_spreadable(Local::<JsObject>::from_bits(v)) {
        return Some(Item::Spread);
    }
    if kinds::is_array(v) {
        return None;
    }
    let rt = cx.rt();
    let key = symbol::well_known(rt, WellKnownSymbol::IsConcatSpreadable);
    let mut o = v;
    loop {
        // (a Proxy is one of the routed kinds: its traps run JS, and it can stand for an Array)
        if exotic::is_routed(kinds::cell_kind(o))
            || props::own_get_with(rt, o, key, Probe::Bits).is_some()
        {
            return None;
        }
        o = object::proto_of(o);
        // `no_spreadable_above` answers for %Array.prototype% and for %Object.prototype% above it.
        if o == NULL
            || (o == rt.root(Root::ObjectPrototype)
                && ready::no_spreadable_above(rt, rt.root(Root::ArrayPrototype), key))
        {
            return Some(Item::One);
        }
    }
}

/// The elements cell of a result while the sources go into it, in order.
struct Fill {
    cell: CellPtr,
    put: InitStores,
    doubles: bool,
    /// The E2 check mode is off (`InitStores`): words may go over in blocks.
    blocks: bool,
    /// The next index.
    at: u32,
}

impl Fill {
    #[inline(always)]
    fn put(&mut self, v: u64) {
        let off = elems::DATA + 8 * self.at as usize;
        if self.doubles {
            let bits = if v == HOLE {
                delems::HOLE
            } else {
                object::double_bits(v)
            };
            object::raw_set(self.cell, off, bits);
        } else {
            self.put.init(self.cell, off, v);
        }
        self.at += 1;
    }

    /// The `n` indices from `from` on of the store of `a`, as far as the cell goes: an index past
    /// the end of the store is a hole.
    #[inline(always)]
    fn indices(&mut self, a: u64, from: u32, n: u32, room: u32) {
        let n = n.min(room - self.at);
        // (an Array with `length` 0 can have a store of any form)
        if n == 0 {
            return;
        }
        let store = Store::of(a).expect("a dense Array");
        let there = n.min(store.end.saturating_sub(from));
        if there > 0 {
            if store.doubles == self.doubles && (self.blocks || self.doubles) {
                let to = elems::DATA + 8 * self.at as usize;
                assert!(from + there <= store.end && self.at + there <= room);
                // SAFETY: the words `from..from + there` are inside the store of the live source,
                // and as many from `at` on are inside the new cell, which has room for `room`
                // elements (asserted). Both cells hold the same form of words. The stores are init
                // stores into the newest cell (E2): no barrier.
                unsafe {
                    let source = (store.cell, elems::DATA + 8 * from as usize);
                    if self.doubles {
                        copy_doubles(source, (self.cell, to), there as usize);
                    } else {
                        copy_block(source, (self.cell, to), there as usize);
                    }
                }
                self.at += there;
            } else {
                for i in from..from + there {
                    self.put(store.at(i).unwrap_or(HOLE));
                }
            }
        }
        for _ in there..n {
            self.put(HOLE);
        }
    }

    /// The `n` indices from `from` on of the store of `a`, turning any hole (or index past the
    /// end of the store) into `undefined`. Copies contiguous non-hole spans in blocks when both
    /// stores hold Values and E2 check is off.
    #[inline(always)]
    fn indices_or_undef(&mut self, a: u64, store: &Store, from: u32, n: u32, room: u32) {
        let n = n.min(room - self.at);
        if n == 0 {
            return;
        }
        let there = n.min(store.end.saturating_sub(from));
        if there > 0 {
            if !store.doubles && !self.doubles && self.blocks {
                let mut at = from;
                let end = from + there;
                while at < end {
                    let words = store.words(at, end - at);
                    match scan::first_of(words, [HOLE]) {
                        None => {
                            self.indices(a, at, end - at, room);
                            at = end;
                        }
                        Some(hole_off) => {
                            if hole_off > 0 {
                                self.indices(a, at, hole_off as u32, room);
                            }
                            self.put(UNDEFINED);
                            at += hole_off as u32 + 1;
                        }
                    }
                }
            } else {
                for i in from..from + there {
                    self.put(store.at(i).unwrap_or(UNDEFINED));
                }
            }
        }
        for _ in there..n {
            self.put(UNDEFINED);
        }
    }

    /// The `n` words from `from..from + n` of the hole-free store of `a` in reverse order.
    #[inline(always)]
    fn reverse_packed(&mut self, store: &Store, from: u32, n: u32, room: u32) {
        assert!(from + n <= store.end && self.at + n <= room && store.doubles == self.doubles);
        if self.blocks || self.doubles {
            let source = (store.cell, elems::DATA + 8 * from as usize);
            let to = (self.cell, elems::DATA + 8 * self.at as usize);
            // SAFETY: `from..from + n` is inside the live source cell and `at..at + n` is inside
            // the brand-new unpublished cell (asserted), two distinct cells with the same form of
            // words. The stores are init stores into the newest cell (E2): no barrier.
            unsafe { copy_reverse(source, to, n as usize) };
            self.at += n;
        } else {
            for i in (from..from + n).rev() {
                self.put(store.at(i).expect("hole-free run"));
            }
        }
    }
}

/// The new Array of `p` in this realm; `fill` puts exactly `p.room` elements. GC point: what
/// `fill` reads lives in the caller's frame (CSS), and no GC point is between its stores.
#[inline(always)]
fn build(rt: &Runtime, p: Plan, fill: impl FnOnce(&mut Fill, u32)) -> u64 {
    let (len, room) = (p.len as u32, p.room as u32);
    // GC points: `s` and `e` live in Rust locals (CSS).
    let s = ready::of(rt).array_shape(rt, p.kind);
    let mut e = UNDEFINED;
    if room > 0 {
        let doubles = elements::storage(p.kind) == Some(elements::Storage::Doubles);
        let kind = if doubles {
            kinds::ELEMENTS_DOUBLE
        } else {
            kinds::ELEMENTS
        };
        // SAFETY: the capacity goes in here, and `fill` puts exactly `room` elements (asserted). It runs
        // no JS and has no GC point.
        let cell = unsafe { rt.alloc_unfilled(kind, elems::DATA + 8 * room as usize) };
        let put = InitStores::new();
        put.init(cell, elems::CAPACITY, int32_bits(room as i32));
        let mut f = Fill {
            cell,
            put,
            doubles,
            blocks: !ep9_heap::e2_check_on(),
            at: 0,
        };
        fill(&mut f, room);
        assert!(f.at == room, "a result with words that nobody wrote");
        e = cell.to_value().to_bits();
    }
    run::new_plain(rt, s, e, len)
}

impl<'s> Cx<'s> {
    /// Steps 2-7 of Array.prototype.concat (§23.1.3.2) on the Object `o` with the arguments
    /// `items`: the result, or `None` if a guard fails (the module table): nothing changed.
    /// `species` is the builtin `get Array [ @@species ]`. One interrupt unit per index of a
    /// spread item: `Err` if the isolate must stop. Runs no JS. GC point.
    pub fn dense_concat(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        items: Args<'s>,
        species: BuiltinId,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        self.concat_items(o.into(), items.len(), |i| items.get(i), species)
    }

    /// [`Cx::dense_concat`] with the one argument `item`.
    pub fn dense_concat_one(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        item: Local<'s>,
        species: BuiltinId,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        self.concat_items(o.into(), 1, |_| item, species)
    }

    /// [`Cx::dense_concat`] with the arguments `items`, for a form of [`crate::leaf::ShortList`].
    pub fn dense_concat_list(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        items: &[Local<'s>],
        species: BuiltinId,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        self.concat_items(o.into(), items.len(), |i| items[i], species)
    }

    #[inline(always)]
    fn concat_items(
        &mut self,
        o: Local<'s, JsObject>,
        count: usize,
        items: impl Fn(usize) -> Local<'s> + Copy,
        species: BuiltinId,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        let all = move || {
            (0..=count).map(move |i| {
                if i == 0 {
                    o.bits()
                } else {
                    items(i - 1).bits()
                }
            })
        };
        let plan = |cx: &Cx<'s>| {
            if !cx.array_species_is_intrinsic(o, species) {
                return None;
            }
            let (rt, mut p) = (cx.rt(), Plan::EMPTY);
            for v in all() {
                match item(cx, v)? {
                    Item::Spread => {
                        p.indices(rt, v, 0, u64::from(object::array_len(v)))?;
                    }
                    Item::One => p.value(v)?,
                }
            }
            Some(p)
        };
        let Some(p) = self.planned(plan)? else {
            return Ok(None);
        };
        let a = build(self.rt(), p, |f, room| {
            for v in all() {
                // The plan took each Array as a spread item: no JS and no GC since.
                if kinds::is_array(v) {
                    f.indices(v, 0, object::array_len(v), room);
                } else {
                    f.put(v);
                }
            }
        });
        call::fast_hit!(32);
        Ok(Some(Self::local(a)))
    }

    /// Steps 10-14 of Array.prototype.slice (§23.1.3.28) and steps 12-15 of
    /// Array.prototype.splice (§23.1.3.31) on the Object `o`: a new Array of the `count` indices
    /// from `from` on, or `None` if a guard fails (the module table): nothing changed. `species`
    /// and the interrupt units: as [`Cx::dense_concat`]. Runs no JS. GC point.
    pub fn dense_slice(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        from: u64,
        count: u64,
        species: BuiltinId,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        let o = o.into();
        if kinds::cell_kind(o.bits()) == kinds::ARGUMENTS.get() {
            return self.slice_of_arguments(o.bits(), from, count);
        }
        let plan = |cx: &Cx<'s>| {
            let mut p = Plan::EMPTY;
            if from.checked_add(count)? > u64::from(u32::MAX)
                || !cx.array_species_is_intrinsic(o, species)
            {
                return None;
            }
            p.indices(cx.rt(), o.bits(), from, count)?;
            Some(p)
        };
        let Some(p) = self.planned(plan)? else {
            return Ok(None);
        };
        let a = build(self.rt(), p, |f, room| {
            f.indices(o.bits(), from as u32, count as u32, room);
        });
        call::fast_hit!(32);
        Ok(Some(Self::local(a)))
    }

    /// [`Cx::dense_slice`] of the arguments object `o`, which is no Array: ArraySpeciesCreate asks nothing.
    /// `None` also if `o` is not as the call made it (`arguments::forward_source`).
    #[inline(never)]
    fn slice_of_arguments(
        &mut self,
        o: u64,
        from: u64,
        count: u64,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        let source = |cx: &Cx<'s>| {
            let (source, n) = crate::arguments::forward_source(cx.rt(), o)?;
            (from.checked_add(count)? <= u64::from(n)).then_some(source)
        };
        // (both are inside a u32 then)
        if source(self).is_none() {
            return Ok(None);
        }
        let all = from as u32..(from + count) as u32;
        let plan = |cx: &Cx<'s>| {
            if !call::human_fast_paths(cx.rt()) {
                return None;
            }
            let source = source(cx)?;
            let mut p = Plan::EMPTY;
            for i in all.clone() {
                p.value(source.get(i))?;
            }
            p.units = count;
            (p.len == count).then_some(p)
        };
        let Some(p) = self.planned(plan)? else {
            return Ok(None);
        };
        // (no JS since the plan)
        let Some(source) = source(self) else {
            return Ok(None);
        };
        let a = build(self.rt(), p, |f, _| {
            all.clone().for_each(|i| f.put(source.get(i)))
        });
        call::fast_hit!(32);
        Ok(Some(Self::local(a)))
    }

    /// A new Array of Get(`o`, i) for each i below `head`, then `items`, then Get(`o`, i) for the `tail.1`
    /// indices from `tail.0` on; all in the opposite order if `turn`. These are the loops of
    /// Array.prototype.toReversed (§23.1.3.33), toSpliced (§23.1.3.35) and with (§23.1.3.39), and of Array.from
    /// (§23.1.2.1) over an Array that iterates as it was made. `None` if a guard fails (the module table):
    /// nothing changed. The interrupt units: as [`Cx::dense_concat`]. Runs no JS. GC point.
    pub fn dense_rebuild(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        head: u64,
        items: impl DoubleEndedIterator<Item = Local<'s>> + Clone,
        tail: (u64, u64),
        turn: bool,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        let o = o.into();
        if !turn
            && tail.1 == 0
            && kinds::is_array(o.bits())
            && head == u64::from(object::array_len(o.bits()))
            && call::human_fast_paths(self.rt())
            && items.clone().next().is_none()
            && let Some(a) = copy_plain::<false>(self.cx, o.bits())?
        {
            call::fast_hit!(32);
            return Ok(Some(Self::local(a)));
        }
        let plan = |cx: &Cx<'s>| {
            let (rt, o) = (cx.rt(), o.bits());
            if !call::human_fast_paths(rt)
                || !kinds::is_array(o)
                || object::proto_of(o) != rt.root(Root::ArrayPrototype)
                || tail.0.checked_add(tail.1)? > u64::from(u32::MAX)
            {
                return None;
            }
            // (also with no element to copy)
            Store::of(o)?;
            let mut p = Plan::EMPTY;
            p.indices(rt, o, 0, head)?;
            for v in items.clone() {
                p.value(v.bits())?;
            }
            p.indices(rt, o, tail.0, tail.1)?;
            if elements::is_holey(p.kind) {
                (p.kind, p.room) = (ek::PACKED_ELEMENTS, p.len);
            }
            Some(p)
        };
        let Some(p) = self.planned(plan)? else {
            return Ok(None);
        };
        let a = build(self.rt(), p, |f, room| {
            let store = Store::of(o.bits()).expect("a dense Array");
            let get = |i: u64| store.at(i as u32).unwrap_or(UNDEFINED);
            if turn {
                if tail.1 == 0
                    && items.clone().next().is_none()
                    && store.doubles == f.doubles
                    && u64::from(store.end) >= head
                    && (store.packed || store.full(0, head as u32) == head as u32)
                {
                    f.reverse_packed(&store, 0, head as u32, room);
                } else {
                    (tail.0..tail.0 + tail.1).rev().for_each(|i| f.put(get(i)));
                    items.clone().rev().for_each(|v| f.put(v.bits()));
                    (0..head).rev().for_each(|i| f.put(get(i)));
                }
            } else if store.packed && u64::from(store.end) >= head.max(tail.0 + tail.1) {
                f.indices(o.bits(), 0, head as u32, room);
                items.clone().for_each(|v| f.put(v.bits()));
                f.indices(o.bits(), tail.0 as u32, tail.1 as u32, room);
            } else {
                f.indices_or_undef(o.bits(), &store, 0, head as u32, room);
                items.clone().for_each(|v| f.put(v.bits()));
                f.indices_or_undef(o.bits(), &store, tail.0 as u32, tail.1 as u32, room);
            }
        });
        call::fast_hit!(32);
        Ok(Some(Self::local(a)))
    }

    /// Steps 5-6 of Array.prototype.flat (§23.1.3.13) on the Array `o` of the length `len`: the new Array, with the
    /// Arrays that are elements opened down to `depth` levels, and how many elements of `o` are in it. If that is
    /// less than `len`, the caller goes on with the steps from the next one: a guard fails there (the module table).
    /// `None`: nothing changed (no element, or a guard fails at the first one), and the caller makes the Array.
    /// `species` and the interrupt units (one per element that is read): as [`Cx::dense_concat`]. Runs no JS. GC
    /// point.
    pub fn dense_flat(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        len: u64,
        depth: u32,
        species: BuiltinId,
    ) -> JsResult<Option<(Local<'s, JsArray>, u64)>> {
        let o = o.into();
        // (a hole at the start has no front: the most frequent way out, so it comes first)
        if !kinds::is_array(o.bits()) || object::array_get(o.bits(), 0).is_none() {
            return Ok(None);
        }
        let done = core::cell::Cell::new(0);
        let plan = |cx: &Cx<'s>| {
            // (true only for an Array)
            if !cx.array_species_is_intrinsic(o, species)
                || u64::from(object::array_len(o.bits())) != len
            {
                return None;
            }
            let mut p = Plan::EMPTY;
            let n = p.flat_front(cx.rt(), o.bits(), depth).filter(|&n| n > 0)?;
            // (room for the elements that the steps put behind the front: one for each, but not very many)
            p.room += (len - u64::from(n)).min(FLAT_SPARE);
            done.set(n);
            Some(p)
        };
        let Some(p) = self.planned(plan)? else {
            return Ok(None);
        };
        let n = done.get();
        let a = build(self.rt(), p, |f, room| {
            f.flat(o.bits(), n, depth, room);
            (f.at..room).for_each(|_| f.put(HOLE));
        });
        call::fast_hit!(32);
        Ok(Some((Self::local(a), u64::from(n))))
    }

    /// `plan` with its interrupt units taken: the answer of `plan` after the last poll. `None` if
    /// a guard fails, `Err` if the isolate must stop.
    #[inline(always)]
    fn planned(&mut self, plan: impl Fn(&Cx<'s>) -> Option<Plan>) -> JsResult<Option<Plan>> {
        let Some(p) = plan(self).filter(Plan::is_dense) else {
            return Ok(None);
        };
        if p.units <= self.free_units() {
            self.cx.budget -= p.units as i64;
            return Ok(Some(p));
        }
        self.take_units(p.units)?;
        Ok(plan(self).filter(Plan::is_dense))
    }

    /// Takes `units` interrupt units, with their polls.
    #[cold]
    #[inline(never)]
    pub(in crate::abi) fn take_units(&mut self, mut units: u64) -> JsResult<()> {
        loop {
            let free = self.free_units().min(units);
            self.cx.budget -= free as i64;
            units -= free;
            if units == 0 {
                return Ok(());
            }
            self.poll_before_unit()?;
        }
    }
}

/// A new Array with the elements of the Array `v`, which has a dense store and no hole (a list that the VM
/// keeps, `own.rs`). GC point: `v` lives in a Rust local (CSS).
#[inline]
pub(crate) fn copy_of(rt: &Runtime, v: u64) -> u64 {
    let (n, kind) = (object::array_len(v), elements::kind_of(v));
    if kind & ek::HOLEY_BIT == 0
        && let Some(a) = run::copy_packed(rt, v, kind, n)
    {
        return a;
    }
    let p = Plan {
        len: u64::from(n),
        room: u64::from(n),
        units: 0,
        kind,
    };
    copy_short(rt, v, p)
}

/// The kind of the result of [`copy_plain`], its `length`, and whether the source kind is holey.
/// `None`: that function does not copy `v`. Not a GC point.
#[inline(always)]
fn plain_kind(rt: &Runtime, v: u64) -> Option<(u8, u32, bool)> {
    let n = object::array_len(v);
    let (kind, holey) = match elements::kind_of(v) {
        have @ (ek::PACKED_INT32 | ek::PACKED_DOUBLE | ek::PACKED_ELEMENTS) => (have, false),
        ek::HOLEY_INT32 | ek::HOLEY_DOUBLE | ek::HOLEY_ELEMENTS
            if object::proto_of(v) == rt.root(Root::ArrayPrototype)
                && (!shape::proto_index_keys(rt)
                    || shape::read_ends_at(rt, rt.root(Root::ArrayPrototype))) =>
        {
            (ek::PACKED_ELEMENTS, true)
        }
        _ => return None,
    };
    Some((kind, n, holey))
}

/// The longest Array that [`copy_plain`] copies at once when polls are due.
const MOST_AT_ONCE: u32 = 1 << 24;

/// A new Array of the values of the Array `v` with `%Array.prototype.values%` as its iterator:
/// `[...v]`. A hole gives undefined, as its `[[Get]]` does. `None` (nothing done), and the caller
/// goes step by step: a store that is not dense, a hole that may show a value of a prototype, or a
/// holey DOUBLE store (undefined does not fit in it). One interrupt unit per element: they come off with their polls
/// before anything is made, as in [`Cx::planned`]; `Err` if the isolate must stop. Runs no JS. GC point: `v` lives in
/// a Rust local (CSS). `SPREAD`: the caller is `[...v]`, which gets a copy of this code of its own.
#[inline(always)]
pub(crate) fn copy_plain<const SPREAD: bool>(cx: &mut interp::Cx, v: u64) -> JsResult<Option<u64>> {
    let rt = cx.rt();
    if !call::human_fast_paths(rt) {
        return Ok(None);
    }
    let Some((mut kind, mut n, mut holey)) = plain_kind(rt, v) else {
        return Ok(None);
    };
    if u64::from(n) <= free_units(cx) {
        cx.budget -= i64::from(n);
    } else if n > MOST_AT_ONCE {
        return Ok(None);
    } else {
        Cx::new(cx).take_units(u64::from(n))?;
        // (a poll can change the Array)
        match plain_kind(rt, v) {
            Some(now) if now.1 <= n => (kind, n, holey) = now,
            _ => return Ok(None),
        }
    }
    if !holey && let Some(a) = run::copy_packed(rt, v, kind, n) {
        return Ok(Some(a));
    }
    let p = Plan {
        len: u64::from(n),
        room: u64::from(n),
        units: u64::from(n),
        kind,
    };
    if holey && n > 16 {
        return Ok(Some(copy_holey(rt, v, p)));
    }
    Ok(Some(copy_short(rt, v, p)))
}

/// The build of [`copy_plain`] for a short store with holes, and what [`copy_of`] does not do itself. GC point: `v` lives
/// in a Rust local (CSS).
#[inline(never)]
fn copy_short(rt: &Runtime, v: u64, p: Plan) -> u64 {
    let n = p.len as u32;
    build(rt, p, |f, room| {
        let store = Store::of(v).expect("a dense Array");
        if store.packed {
            return f.indices(v, 0, n, room);
        }
        for i in 0..n {
            f.put(store.at(i).unwrap_or(UNDEFINED));
        }
    })
}

/// The build of [`copy_plain`] for a long store that can have holes: most have none. If the store
/// is actually hole-free, copy directly into the packed counterpart of its kind (so a hole-free
/// `HOLEY_INT32` stays `PACKED_INT32`). Otherwise copy contiguous non-hole spans in blocks and
/// turn each hole into `undefined`. GC point: `v` lives in a Rust local (CSS).
#[inline(never)]
fn copy_holey(rt: &Runtime, v: u64, p: Plan) -> u64 {
    let n = p.len as u32;
    let store = Store::of(v).expect("a dense Array");
    if store.end >= n && scan::first_of(store.words(0, n), [store.hole()]).is_none() {
        let packed_kind = elements::kind_of(v) & !ek::HOLEY_BIT;
        if let Some(a) = run::copy_packed(rt, v, packed_kind, n) {
            return a;
        }
    }
    build(rt, p, |f, room| {
        let store = Store::of(v).expect("a dense Array");
        f.indices_or_undef(v, &store, 0, n, room);
    })
}
