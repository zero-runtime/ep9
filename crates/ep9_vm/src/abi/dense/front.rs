//! The front of a dense store: elements that go at index 0, and places for new ones there
//! (ARRAY-SHIFT). `shift`, `splice` near the start and `unshift` move the few elements before the
//! change, or none, and not the many after it.
//!
//! ```text
//!   drop_front   shift, splice(0, k)       | head | 0 1 2 3 4 5 |. . .|
//!                                          | .  | head | 1 2 3 4 5 |. . .|     the START moves, no element
//!   slide_down   push with no room at the end, or a start at its limit
//!                                          | head | 1 2 3 4 5 . . . . . .|     the free front is room again
//!   open_front   unshift                   |. . .| head | 1 2 3 4 5 |. . .|    a grown store has free places
//!                                          |. .| head | x 1 2 3 4 5 |. . .|    at both ends
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | the start moves by `Heap::trim_front` | it says which stores can; the others move their elements as before |
//! | only a large store ([`Heap::front_room`]) has free places before its start | the words before the start of a small cell belong to nobody: a full small store grows, and then it is a large one or a new one |
//! | a slide moves `n` elements for at least `n` / [`SHARE`] free places, or for [`HALF`] | so many calls come before the next slide: the cost of a call does not grow with the Array |
//! | a slide leaves some free places at the end that it comes from | `push` and `unshift` in turn do not slide at each call |
//! | places are left at the front of a long store only if they are enough for a slide, or if the store can grow ([`grows_well`]); else the elements move | a store that does not grow for `push(shift())` today must not need twice its memory, or end at the limit of the heap |
//! | no interrupt unit for a start that moves; one per [`UNIT_WORDS`] words for the rare move of all elements in `shift`, `splice` and `unshift`, and none for the one in `push`, as for a store that grows; no poll in it | no loop runs (H23); the next back edge or call polls |
//! | a small store moves its elements while they are few ([`FEW_SMALL`]) | the start that moves costs it garbage, a large store has none |
//!
//! [`Heap::front_room`]: ep9_heap::Heap::front_room

use ep9_heap::Heap;
use ep9_heap::layout::MAX_SMALL_SIZE;

use super::*;

/// The fewest elements that a change at the front of a large store leaves in place for the start to move:
/// fewer move faster than the bits of a cell.
const FEW: u32 = 32;
/// [`FEW`] of a small store, which cannot use the places before its start again: a queue of 101 elements or
/// more makes a new store now and then, and with many of them in turn that is twice the memory and more cache
/// misses. 150,000 queues of 60 took 2.4 times as long with 32 here. One queue of 100 takes 29 ns for a turn
/// with this number and 26 with 32 (x86-64). V8 also moves up to 100 elements.
pub(super) const FEW_SMALL: u32 = 100;
/// Elements per free place at which a slide is worth its cost.
const SHARE: u32 = 8;
/// The most free places before the start of a store.
const MOST: u32 = (Heap::MAX_FRONT_ROOM / 8) as u32;
/// The most places by which elements go up for the next `unshift`: the start can then move both ways.
const HALF: u32 = MOST / 2;
/// Words of a slide per interrupt unit.
const UNIT_WORDS: u32 = 64;
/// A store of so many places or fewer grows with no question (512 KiB).
const EASY: u32 = 1 << 16;
/// The most places of a store on a page.
pub(super) const SMALL: u32 = ((MAX_SMALL_SIZE - elems::DATA) / 8) as u32;

/// How [`Store::open_front`] makes places.
#[derive(Clone, Copy, Debug)]
pub(super) enum Way {
    /// They are there, before the start.
    Room,
    /// The elements go up by so many places.
    Up(u32),
    /// A new store of so many places.
    Grow(u32),
}

/// Whether a change moves the `head` elements before it and not the `tail` after it, in a store of `cap`
/// places: when they are clearly fewer. (Two changes near the middle, one after the other, go over the same
/// tail, which is in the cache then: the head with a few elements less was 15% slower.)
#[inline(always)]
pub(super) fn is_front(head: u32, tail: u32, cap: u32) -> bool {
    let few = if cap <= SMALL { FEW_SMALL } else { FEW };
    u64::from(tail) >= u64::from(head) + u64::from(head / 4) + u64::from(few)
}

/// The interrupt units of a slide of `words` words.
#[inline(always)]
pub(super) fn units(words: u32) -> i64 {
    i64::from(words / UNIT_WORDS)
}

/// All but a quarter of `n` free places.
#[inline(always)]
fn most_of(n: u32) -> u32 {
    n - n / 4
}

/// Whether a store of `cap` places that grows for `end` elements gets enough free places, and the heap has
/// room for it: false near the largest store and near the limit of the heap.
#[cold]
#[inline(never)]
fn grows_well(rt: &Runtime, cap: u32, end: u32) -> bool {
    let new = object::grown_capacity(cap as usize, end as usize);
    new - end as usize >= (end / SHARE) as usize && rt.heap.has_room(elems::DATA + 8 * new)
}

impl Store {
    /// The store of `a` is the cell `c` now, a start of the same elements cell or a new one, with `cap`
    /// places of which `end` have elements.
    #[inline(always)]
    fn at_start(self, rt: &Runtime, a: u64, c: CellPtr, cap: u32, end: u32) -> Store {
        // SAFETY: an int32 is no cell, and `CAPACITY` is a slot of every elements cell.
        unsafe { store_non_cell(c, elems::CAPACITY, int32_bits(cap as i32)) };
        let e = c.to_value().to_bits();
        object::wr(&rt.heap, object::cell(a), obj::ELEMENTS, e);
        Store {
            cell: c,
            end,
            ..self
        }
    }

    /// The free places before the start; `None` for a store that can have none.
    #[inline(always)]
    fn front_room(&self, rt: &Runtime) -> Option<u32> {
        // SAFETY: the cell is live (crate invariant).
        let room = unsafe { rt.heap.front_room(self.cell) };
        // (a small cell, or a large one whose start is the first one)
        let large = room > 0 || elems::DATA + 8 * self.capacity() as usize > MAX_SMALL_SIZE;
        large.then_some((room / 8) as u32)
    }

    /// The first `n` elements of the store of `a` go: element `n` is element 0 then. The new store, and the
    /// elements that moved for it (0 but for a slide). The caller writes `length`. Not a GC point.
    #[inline(always)]
    pub(super) fn drop_front(self, rt: &Runtime, a: u64, n: u32) -> (Store, u32) {
        debug_assert!(n > 0 && n <= self.end);
        let cap = self.capacity();
        if rt.heap.moves_in_blocks() && (cap <= EASY || self.can_leave_front(rt, n)) {
            assert!(n <= cap);
            // SAFETY: the live elements cell of `a`, whose size is that of its capacity. The first `n` data
            // words go, so word0 and the capacity stay at least. `at_start` writes the capacity and the one
            // slot that names the cell (no two Arrays have one store), with no GC point before it.
            if let Some(c) = unsafe { rt.heap.trim_front(self.cell, 8 * n as usize) } {
                return (self.at_start(rt, a, c, cap - n, self.end - n), 0);
            }
        }
        self.drop_by_move(rt, a, n)
    }

    /// Whether a long store can leave `n` more places free before its start: a slide uses them later, or the
    /// store can grow for the next `push` or insert, which has no place at the end then.
    #[inline(always)]
    fn can_leave_front(&self, rt: &Runtime, n: u32) -> bool {
        // SAFETY: the cell is live (crate invariant).
        let front = (unsafe { rt.heap.front_room(self.cell) } / 8) as u32;
        let (cap, rest) = (self.capacity(), self.end - n);
        // (a queue of this length fills the places at the end, and leaves as many at the front)
        let free = front + cap - rest;
        free >= MOST || most_of(free) >= rest / SHARE || grows_well(rt, cap, cap + 1)
    }

    /// [`Store::drop_front`] of a store whose start cannot move so far now.
    #[cold]
    #[inline(never)]
    fn drop_by_move(self, rt: &Runtime, a: u64, n: u32) -> (Store, u32) {
        let rest = self.end - n;
        if let Some(room @ 1..) = self.front_room(rt)
            && rt.heap.moves_in_blocks()
        {
            return (self.slide_down(rt, a, n, room), rest);
        }
        self.move_words(rt, n, 0, rest);
        self.clear(rt, rest, self.end);
        (Store { end: rest, ..self }, rest)
    }

    /// The start goes back over `by` free places, and the elements from `from` on go to the new index 0.
    fn slide_down(self, rt: &Runtime, a: u64, from: u32, by: u32) -> Store {
        let (cap, rest) = (self.capacity(), self.end - from);
        debug_assert!(self.front_room(rt).is_some_and(|room| by > 0 && by <= room));
        // SAFETY: the live elements cell of `a` with `by` free places before it. `at_start` writes the
        // capacity and the slot of `a`, and the two lines after it each of the new words.
        let c = unsafe { rt.heap.grow_front(self.cell, 8 * by as usize) };
        let s = self.at_start(rt, a, c, cap + by, rest);
        s.move_words(rt, by + from, 0, rest);
        s.clear(rt, rest, by + self.end);
        s
    }

    /// How `n` places before index 0 come to be; `None` if the elements of this store move as before (a small
    /// store with room at its end). Not a GC point.
    #[inline(always)]
    pub(super) fn front_way(&self, rt: &Runtime, n: u32) -> Option<Way> {
        if !rt.heap.moves_in_blocks() {
            return None;
        }
        match self.front_room(rt) {
            Some(room) if room >= n => Some(Way::Room),
            None if self.capacity() - self.end >= n => None,
            room => self.front_way_rest(rt, n, room.is_some()),
        }
    }

    #[cold]
    #[inline(never)]
    fn front_way_rest(&self, rt: &Runtime, n: u32, large: bool) -> Option<Way> {
        let cap = self.capacity();
        let free = cap - self.end;
        let by = most_of(free).min(HALF);
        if large && by >= n && (by == HALF || by >= self.end / SHARE) {
            return Some(Way::Up(by));
        }
        let end = self.end.checked_add(n)?;
        if free >= n && !grows_well(rt, cap, end) {
            // (the places at the end are enough)
            return None;
        }
        let cap = object::grown_capacity(cap as usize, end as usize).max(4);
        let size = elems::DATA + 8 * cap;
        (size > MAX_SMALL_SIZE).then_some(Way::Grow(cap as u32))
    }

    /// The elements that `way` moves.
    pub(super) fn way_moves(&self, way: Way) -> u32 {
        match way {
            Way::Room => 0,
            Way::Up(_) | Way::Grow(_) => self.end,
        }
    }

    /// `n` more places before index 0 of the store of `a`, by `way` ([`Store::front_way`]): element 0 is
    /// element `n` then. They hold old data: the caller writes each of them, and `length`, before the
    /// next GC point. GC point for [`Way::Grow`], before that: `a` and the cell live in Rust locals (CSS).
    #[inline(always)]
    pub(super) fn open_front(self, rt: &Runtime, a: u64, n: u32, way: Way) -> Store {
        let cap = self.capacity();
        match way {
            Way::Room => {
                // SAFETY: the live elements cell of `a` with at least `n` free places before it
                // (`front_way`); the capacity and the slot follow, and the caller writes the places.
                let c = unsafe { rt.heap.grow_front(self.cell, 8 * n as usize) };
                self.at_start(rt, a, c, cap + n, self.end + n)
            }
            Way::Up(by) => self.slide_up(rt, a, n, by),
            Way::Grow(cap) => self.grow_for_front(rt, a, n, cap),
        }
    }

    #[cold]
    #[inline(never)]
    fn slide_up(self, rt: &Runtime, a: u64, n: u32, by: u32) -> Store {
        let cap = self.capacity();
        assert!(n <= by && by <= cap - self.end);
        self.move_words(rt, 0, by, self.end);
        if by == n {
            return Store {
                end: self.end + n,
                ..self
            };
        }
        let go = by - n;
        // SAFETY: as in `drop_front`: `go` is below the capacity.
        let c = unsafe { rt.heap.trim_front(self.cell, 8 * go as usize) };
        // (the start of a large cell: it had fewer than `n` free places, and `HALF` more are below the limit)
        let c = c.expect("the start of a large store can go up by HALF places");
        self.at_start(rt, a, c, cap - go, self.end + n)
    }

    #[cold]
    #[inline(never)]
    fn grow_for_front(self, rt: &Runtime, a: u64, n: u32, cap: u32) -> Store {
        let at = |i: u32| elems::DATA + 8 * i as usize;
        let used = self.end + n;
        assert!(used <= cap);
        // All free places before the elements, as far as the start can go.
        let front = (cap - used).min(MOST);
        let c = if self.doubles {
            let c = elements::new_double_cell(rt, cap as usize);
            for i in 0..self.end {
                object::raw_set(c, at(front + n + i), object::raw_get(self.cell, at(i)));
            }
            c
        } else {
            let c = rt.alloc(kinds::ELEMENTS, at(cap));
            // No GC point from here to the store of `c` (E2). The old cell lived in this frame.
            let put = InitStores::new();
            put.init(c, elems::CAPACITY, int32_bits(cap as i32));
            for i in front..front + n {
                put.init(c, at(i), HOLE);
            }
            if ep9_heap::e2_check_on() {
                for i in 0..self.end {
                    put.init(c, at(front + n + i), object::rd(self.cell, at(i)));
                }
            } else {
                // SAFETY: `0..end` lies in the live old cell, `front + n..front + used` in the new one that
                // nothing else knows.
                unsafe {
                    copy_block((self.cell, at(0)), (c, at(front + n)), self.end as usize);
                }
            }
            for i in front + used..cap {
                put.init(c, at(i), HOLE);
            }
            c
        };
        let c = if front == 0 {
            c
        } else {
            // SAFETY: the new cell, which only this frame knows, of `cap` places with `front` below it.
            let c = unsafe { rt.heap.trim_front(c, 8 * front as usize) };
            c.expect("the start of a new large store can go up by MOST places")
        };
        self.at_start(rt, a, c, cap - front, used)
    }

    /// `delete` elements at `start` give their places to `count` others, and the elements before `start`
    /// move for it (for more places by `way`). The new store and the elements that moved beside those before
    /// `start`. The caller writes the `count` places at `start` and `length`. GC point as
    /// [`Store::open_front`].
    #[inline(always)]
    pub(super) fn replace_front(
        self,
        rt: &Runtime,
        a: u64,
        (start, delete, count): (u32, u32, u32),
        way: Option<Way>,
    ) -> (Store, u32) {
        if let Some(way) = way {
            let (more, moves) = (count - delete, self.way_moves(way));
            let s = self.open_front(rt, a, more, way);
            s.move_words(rt, more, 0, start);
            (s, moves)
        } else {
            let less = delete - count;
            self.move_words(rt, 0, less, start);
            self.drop_front(rt, a, less)
        }
    }
}

/// Room for one more element in the store of the Array `a`, which `length` fills: true if it has free places
/// before its start, enough for the cost of a slide, and the elements went down to them. Not a GC point.
/// In line only the test that ends it for each small store.
#[inline(always)]
pub(crate) fn room_at_end(rt: &Runtime, a: u64) -> bool {
    let e = object::rd(object::cell(a), obj::ELEMENTS);
    // SAFETY: the elements cell of `a` is live (crate invariant).
    e != UNDEFINED && unsafe { rt.heap.front_room(object::cell(e)) } > 0 && take_front(rt, a)
}

/// [`room_at_end`] of a store with free places before its start.
#[cold]
#[inline(never)]
fn take_front(rt: &Runtime, a: u64) -> bool {
    if !rt.heap.moves_in_blocks() {
        return false;
    }
    let Some(store) = Store::of(a) else {
        return false;
    };
    if store.end < store.capacity() {
        return false;
    }
    let by = most_of(store.front_room(rt).unwrap_or(0));
    if by == 0 || by < store.end / SHARE && grows_well(rt, store.capacity(), store.end + 1) {
        return false;
    }
    store.slide_down(rt, a, 0, by);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{config, isolate};
    use crate::{DenseShift, Dispatch, Isolate, string};

    /// What the Arrays of a test hold.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Holds {
        Ints,
        Doubles,
        Strings,
        /// Strings and a hole at each 9th index, not at the last one.
        Holes,
    }

    const ALL: [Holds; 4] = [Holds::Ints, Holds::Doubles, Holds::Strings, Holds::Holes];

    impl Holds {
        fn item(self, rt: &Runtime, i: u32) -> u64 {
            match self {
                Holds::Ints => int32_bits(i as i32),
                Holds::Doubles => Value::double(f64::from(i) + 0.5).to_bits(),
                _ => string::new_string_latin1(rt, format!("s{i}").as_bytes()),
            }
        }

        /// An Array of `n` elements, and what it holds.
        fn array(self, rt: &Runtime, n: u32) -> (u64, Vec<Option<u32>>) {
            let a = object::new_array(rt, 0);
            for i in 0..n {
                let v = self.item(rt, i);
                assert!(object::array_set(rt, a, i, v));
            }
            let mut want: Vec<_> = (0..n).map(Some).collect();
            if self == Holds::Holes {
                for i in (4..n - 1).step_by(9) {
                    assert!(object::array_set(rt, a, i, HOLE));
                    want[i as usize] = None;
                }
            }
            (a, want)
        }

        /// `a` holds the items of `want`, and its store is whole.
        fn check(self, rt: &Runtime, a: u64, want: &[Option<u32>], what: &str) {
            assert_eq!(object::array_len(a) as usize, want.len(), "{what}");
            for (i, &w) in want.iter().enumerate() {
                self.is(rt, object::array_get(a, i as u32), w, what);
            }
            elements::check(a).unwrap_or_else(|e| panic!("{what}: {e}"));
        }

        fn is(self, rt: &Runtime, v: Option<u64>, want: Option<u32>, what: &str) {
            let same = match (v, want) {
                (Some(v), Some(i)) if matches!(self, Holds::Strings | Holds::Holes) => {
                    string::to_rust_string(v) == format!("s{i}")
                }
                (Some(v), Some(i)) => v == self.item(rt, i),
                (v, w) => v.is_none() && w.is_none(),
            };
            assert!(same, "{what}: {v:x?} is not item {want:?}");
        }
    }

    fn cell_of(a: u64) -> (usize, u32) {
        let s = Store::of(a).expect("a dense Array");
        (s.cell.addr(), s.capacity())
    }

    /// Runs `f` in a new isolate, then collects and verifies its heap.
    fn with_cx(f: impl FnOnce(&mut Cx<'_>, &Runtime)) {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        {
            let iso: &mut Isolate = &mut iso;
            f(&mut Cx::new(&mut iso.cx), &iso.rt);
        }
        iso.collect_garbage();
        iso.verify_heap().unwrap();
    }

    /// `shift` moves the start, for each form of a store, on a page and in a large object, young, old, and old
    /// with a young element; each kind of GC keeps the elements right after.
    #[test]
    fn shift_moves_the_start_of_each_store() {
        with_cx(|cx, rt| {
            for holds in ALL {
                for n in [FEW_SMALL + 1, 200, 1_022, 1_023, 5_000] {
                    for age in 0..3 {
                        let what = format!("{holds:?} {n} age {age}");
                        let (a, mut want) = holds.array(rt, n);
                        let o: Local<'_, JsObject> = Local::from_bits(a);
                        if age > 0 {
                            rt.heap.collect();
                        }
                        if age > 1 {
                            let i = n - 1;
                            assert!(object::array_set(rt, a, i, holds.item(rt, 90_000)));
                            want[i as usize] = Some(90_000);
                        }
                        let budget = cx.inner().budget;
                        let mut moved = 0;
                        for turn in 0..5 {
                            let before = cell_of(a);
                            let first = if turn % 2 == 0 {
                                cx.dense_shift_run(o).expect("the short way")
                            } else {
                                match cx.dense_shift(o) {
                                    Ok(Some(DenseShift::Done(v))) => v,
                                    r => panic!("{what}: {r:?}"),
                                }
                            };
                            let gone = want.remove(0);
                            let got = first.bits();
                            holds.is(rt, (got != UNDEFINED).then_some(got), gone, &what);
                            let now = cell_of(a);
                            // (after the first turn the shortest Array moves its elements; so does a small
                            // store while the sweeper thread works)
                            if now.0 != before.0 {
                                assert!(want.len() >= FEW_SMALL as usize, "{what}");
                                assert_eq!(now, (before.0 + 8, before.1 - 1), "{what}");
                                moved += 1;
                            }
                            holds.check(rt, a, &want, &what);
                            match turn {
                                1 => rt.heap.collect_minor(),
                                3 => rt.heap.collect(),
                                _ => {}
                            }
                            rt.heap.verify().unwrap_or_else(|e| panic!("{what}: {e:?}"));
                        }
                        if n > 1_022 {
                            assert_eq!((moved, cx.inner().budget), (5, budget), "{what}");
                        }
                    }
                }
            }
        });
    }

    /// A queue of up to [`FEW_SMALL`] elements in a small store moves them, so it makes no garbage.
    #[test]
    fn a_short_queue_keeps_its_small_store() {
        with_cx(|cx, rt| {
            for holds in ALL {
                for n in [20, 60, FEW_SMALL] {
                    let (a, _) = holds.array(rt, n);
                    let o: Local<'_, JsObject> = Local::from_bits(a);
                    let (cell, bytes) = (cell_of(a), rt.heap.allocated_bytes());
                    for _ in 0..3 * n {
                        cx.inner().budget = crate::interp::BUDGET;
                        let v = cx.dense_shift_run(o).expect("the short way").bits();
                        let v = if v == UNDEFINED { HOLE } else { v };
                        assert!(object::array_set(rt, a, n - 1, v));
                    }
                    assert_eq!(rt.heap.allocated_bytes(), bytes, "{holds:?} {n}");
                    assert_eq!(cell_of(a), cell, "{holds:?} {n}");
                }
            }
        });
    }

    /// A queue that has the same length at each turn makes no store after the first ones: the free front is
    /// used again, for a start that reaches its limit too.
    #[test]
    fn a_queue_uses_its_front_again() {
        with_cx(|cx, rt| {
            for (n, turns) in [(1_100, 30_000), (40_000, 90_000)] {
                let (a, _) = Holds::Ints.array(rt, n);
                let o: Local<'_, JsObject> = Local::from_bits(a);
                let mut bytes = 0;
                for i in 0..turns {
                    if i == n + 10 {
                        bytes = rt.heap.allocated_bytes();
                    }
                    let v = cx.dense_shift_run(o).expect("the short way");
                    assert_eq!(v.bits(), int32_bits((i % n) as i32));
                    assert!(object::array_set(rt, a, n - 1, v.bits()));
                }
                assert_eq!(rt.heap.allocated_bytes(), bytes, "no new store");
                assert!(cell_of(a).1 <= 2 * n, "{n}");
                assert_eq!(object::array_len(a), n);
                elements::check(a).unwrap();
            }
        });
    }

    /// At the limit of the heap a long store with few free places keeps its cell for `push` or an insert in
    /// the middle after `shift`, and for `unshift` after `pop`: the elements move, as they do where a store
    /// has no front.
    #[test]
    fn a_full_heap_needs_no_second_store() {
        const N: u32 = 1 << 20;
        let mut config = config(Dispatch::DEFAULT, false);
        // (the store has 8 MiB, one of twice the size does not fit beside it)
        config.heap.max_heap_bytes = 20 << 20;
        let mut iso = isolate(config);
        let iso: &mut Isolate = &mut iso;
        let rt = &iso.rt;
        let mut cx = Cx::new(&mut iso.cx);
        let turns = |cx: &mut Cx<'_>, n: u32| {
            let a = object::new_array(rt, n as usize);
            for i in 0..n {
                assert!(object::array_set(rt, a, i, int32_bits(i as i32)));
            }
            let (before, o) = (cell_of(a), Local::<JsObject>::from_bits(a));
            assert_eq!(before.1, n, "no free place");
            let bytes = rt.heap.allocated_bytes();
            for i in 0..12 {
                let Ok(Some(DenseShift::Done(v))) = cx.dense_shift(o) else {
                    panic!("the fast path");
                };
                assert_eq!(v.bits(), int32_bits(i));
                assert!(object::array_set(rt, a, n - 1, v.bits()));
            }
            for i in (0..12).rev() {
                let v = cx.dense_pop(o).expect("the fast path");
                assert_eq!(v.bits(), int32_bits(i));
                let len = cx.dense_replace_one(o, 0, 0, Some(v));
                assert_eq!(len, Ok(Some(u64::from(n))));
            }
            if n > EASY {
                // (an insert in the middle needs the place at the end that `shift` makes)
                let Ok(Some(DenseShift::Done(v))) = cx.dense_shift(o) else {
                    panic!("the fast path");
                };
                for (at, delete, item, len) in [
                    (n / 2, 0, Some(v), n),
                    (n / 2, 1, None, n - 1),
                    (0, 0, Some(v), n),
                ] {
                    let done = cx.dense_replace_one(o, at.into(), delete, item);
                    assert_eq!(done, Ok(Some(len.into())));
                }
            }
            assert_eq!(rt.heap.allocated_bytes(), bytes, "no new store");
            assert_eq!(cell_of(a), before);
            for i in [0, 1, 11, 12, n / 2, n - 2, n - 1] {
                assert_eq!(object::array_get(a, i), Some(int32_bits(i as i32)));
            }
            elements::check(a).unwrap();
        };
        turns(&mut cx, N);
        // The longest store that moves its start with no question: `push` moves the elements back. There is
        // room for it (512 KiB), and not for one of twice the size.
        rt.heap.collect();
        let (fill, mut n) = (object::new_array(rt, 0), 0);
        for size in (16..24).rev().map(|shift| 1 << shift) {
            while rt.heap.has_room(size + (700 << 10)) && rt.heap.has_room(1_400 << 10) {
                assert!(object::array_set(
                    rt,
                    fill,
                    n,
                    object::new_array(rt, size / 8)
                ));
                n += 1;
            }
        }
        turns(&mut cx, EASY);
        core::hint::black_box(fill);
        assert!(grows_well(rt, 1_000, 1_001));
        for most in [object::arr::MAX_HOLEY, object::arr::MAX_LENGTH] {
            assert!(!grows_well(rt, most - 9, most - 8), "not twice as large");
        }
    }

    /// `unshift` one by one, with some `push` and `shift`: the ways of the front come in turn, and few
    /// elements move for each call.
    #[test]
    fn unshift_finds_places_before_the_first_element() {
        with_cx(|cx, rt| {
            for holds in [Holds::Ints, Holds::Doubles, Holds::Strings] {
                let (a, mut want) = holds.array(rt, 1_000);
                let mut want: std::collections::VecDeque<_> = want.drain(..).collect();
                let o: Local<'_, JsObject> = Local::from_bits(a);
                let mut ways = [0u32; 4];
                for i in 0..12_000 {
                    let store = Store::of(a).unwrap();
                    ways[match store.front_way(rt, 1) {
                        None => 0,
                        Some(Way::Room) => 1,
                        Some(Way::Up(_)) => 2,
                        Some(Way::Grow(_)) => 3,
                    }] += 1;
                    let v: Local<'_> = Local::from_bits(holds.item(rt, 5_000 + i));
                    let n = cx.dense_replace_run(o, 0, 0, &[v], 0);
                    cx.inner().budget = crate::interp::BUDGET;
                    want.push_front(Some(5_000 + i));
                    if n.is_none() {
                        // (a small full store)
                        assert_eq!(
                            cx.dense_replace_one(o, 0, 0, Some(v)),
                            Ok(Some(want.len() as u64))
                        );
                    }
                    if i % 5 == 0 {
                        let v = holds.item(rt, i);
                        assert!(object::array_set(rt, a, want.len() as u32, v));
                        want.push_back(Some(i));
                    }
                    if i % 7 == 0 {
                        cx.dense_shift_run(o).expect("the short way");
                        want.pop_front();
                    }
                    if i % 4_000 == 0 {
                        rt.heap.collect_minor();
                        rt.heap.verify().unwrap();
                    }
                }
                let want: Vec<_> = want.into_iter().collect();
                holds.check(rt, a, &want, "unshift");
                assert!(ways[1] > 9_000, "most calls find a free place: {ways:?}");
                assert!(ways[2] > 0 && ways[3] > 0, "{ways:?}");
                assert!(ways[2] + ways[3] < 40, "a slide is rare: {ways:?}");
            }
        });
    }

    /// `splice` near the start: more, fewer and no items for the deleted elements, on both sizes of a store
    /// and with each way of the front, against the same change of a `Vec`.
    #[test]
    fn splice_near_the_start_moves_the_elements_before_it() {
        with_cx(|cx, rt| {
            for holds in ALL {
                for n in [150, 1_000, 4_000] {
                    let (a, mut want) = holds.array(rt, n);
                    let o: Local<'_, JsObject> = Local::from_bits(a);
                    for (turn, (start, delete, count)) in (0u32..).zip([
                        (3, 1u64, 0),
                        (3, 2, 1),
                        (5, 0, 1),
                        (0, 0, 3),
                        (2, 1, 4),
                        (0, 4, 0),
                        (7, 0, 2),
                        (1, 40, 2),
                        (0, 0, 1),
                    ]) {
                        let what = format!("{holds:?} {n}: splice({start}, {delete}) + {count}");
                        let ids: Vec<u32> = (0..count).map(|i| 70_000 + 10 * turn + i).collect();
                        // (on the stack, where the scan of the GC sees them)
                        let mut items = [Local::undefined(); 4];
                        for (slot, &i) in items.iter_mut().zip(&ids) {
                            *slot = Local::from_bits(holds.item(rt, i));
                        }
                        let items = &items[..ids.len()];
                        let more = delete.saturating_sub(items.len() as u64);
                        if turn % 2 == 1
                            || cx
                                .dense_replace_run(o, start, delete, items, more)
                                .is_none()
                        {
                            let r = cx.dense_replace_list(o, start, delete, items);
                            assert!(matches!(r, Ok(Some(_))), "{what}: {r:?}");
                        }
                        let at = start as usize;
                        want.splice(at..at + delete as usize, ids.into_iter().map(Some));
                        holds.check(rt, a, &want, &what);
                        if turn % 3 == 0 {
                            rt.heap.collect_minor();
                        }
                        rt.heap.verify().unwrap_or_else(|e| panic!("{what}: {e:?}"));
                    }
                }
            }
        });
    }

    /// Down to no element and up again, and an item that needs another form of the store.
    #[test]
    fn an_empty_store_takes_new_elements_at_both_ends() {
        with_cx(|cx, rt| {
            for n in [100, 3_000] {
                let (a, _) = Holds::Ints.array(rt, n);
                let o: Local<'_, JsObject> = Local::from_bits(a);
                assert_eq!(
                    cx.dense_replace_run(o, 0, u64::from(n), &[], u64::from(n)),
                    Some(0)
                );
                assert_eq!(object::array_len(a), 0);
                assert!(cx.dense_shift_run(o).expect("length 0").is_undefined());
                elements::check(a).unwrap();
                for i in 0..2 * n {
                    assert!(object::array_set(rt, a, i, int32_bits(i as i32)));
                }
                let half: Local<'_> = Local::number(0.5);
                assert_eq!(
                    cx.dense_replace_one(o, 0, 0, Some(half)),
                    Ok(Some(u64::from(2 * n) + 1))
                );
                assert_eq!(elements::kind_of(a), elements::kind::PACKED_DOUBLE);
                assert_eq!(object::array_get(a, 0), Some(half.bits()));
                assert_eq!(
                    object::array_get(a, 2 * n),
                    Some(int32_bits(2 * n as i32 - 1))
                );
                rt.heap.collect();
                elements::check(a).unwrap();
            }
        });
    }
}
