//! The megamorphic stub cache (owner M4-P3 IC2; OI-09, H16-Q3): a per-isolate table from
//! (operation, receiver shape, name) to a handler, probed by the miss path of a megamorphic
//! named-property site, and by each private-name access (`ic/private.rs`). V8's stub cache.
//!
//! ```text
//!  megamorphic site (slot = hole, int32 MEGA)     Runtime::stub_cache (8192 entries, Rust memory)
//!   ic::load / ic::store: a miss, then a probe in   index = hash(op, ShapeId, name)
//!   the 0x21/0x24/0x25 fast body or cold body       entry: key = op << 32 | ShapeId
//!     ic::mega_(store_)fast, handler_mega_* ─probe─>         name (an atom's bits)
//!       None -> the runtime call below                     handler (a smi handler or an
//!   miss path: slow::get_named / get_super / set_named     IC_HANDLER cell of ic.rs)
//!     ic::mega_load / ic::mega_store ──probe──>
//!       Some(handler) -> the handler code of ic.rs
//!       None          -> the generic op, then
//!     ic::record on a megamorphic entry ──insert─>  (the entry there is replaced)
//!
//!  every GC (a weak source of the heap) ──flush──> every entry empty
//! ```
//!
//! Rules:
//! - The probe is not in `ic::load` / `ic::store`: there it would cost every monomorphic hit
//!   two more loads (the site's name operand and the runtime pointer; measured +1.4%
//!   instructions on t0-prop, mac a64). M7-P1 NAMEDLOAD: the `GetNamedProperty` (0x21)
//!   handler probes in its cold body, before its runtime call (`ic::get_named_cold`). M10
//!   LEVER-12: a one-byte 0x21 probes in its fast body, on the MEGA branch only
//!   (`ic::load_or_mega`), so a mono hit still loads neither value; Wide and ExtraWide probe
//!   in the cold body. A hit skips the runtime call (`slow::get_named`), which probes again
//!   only after a miss. On TS 29.09 M of 29.16 M megamorphic loads hit (M7-P1, mac a64).
//!   M8-P0 TS-STORE and M10-P2: 0x24 and 0x25 the same (`store_or_mega`, `handler_mega_store`).
//! - Handlers are the IC handlers of `ic.rs`, so a hit runs the same handler code as a
//!   monomorphic or polymorphic case: smi field handlers and `ARRAY_LENGTH` (loads and stores),
//!   `PROTO_LOAD` and `MISSING` (loads, through their validity cell), `ADD` (stores; a 0x24
//!   store checks its validity cell). `SLOW` cases and string receivers are never stored (a
//!   string's ShapeId is 0, and no entry has ShapeId 0).
//! - The operation is part of the key ([`Op`]): a field that a load reads is not always one
//!   that a store may write (read-only) or that CreateDataProperty keeps (attributes), and a
//!   0x24 add checks the chain while a 0x25 add does not.
//! - A case is the same for every site with that operation and name (its handler depends
//!   only on the receiver shape, the name and the prototype chain, which the validity cell
//!   guards), so one entry serves every megamorphic site.
//! - **Weak, flushed at every GC (plan rule 8, H16 K7, H16-Q3 default).** The table is Rust
//!   memory and the GC does not trace it: it keeps no shape, name or handler alive. A weak
//!   source of the heap ([`StubCache::new`]) empties it in every collection, before the
//!   sweep frees anything, so no entry outlives a GC and a ShapeId or an atom address that a
//!   dead cell leaves free can never match an old entry. The table holds no Value across a GC
//!   point: [`insert`] runs after the miss path's last allocation, and [`probe`] neither
//!   allocates nor calls.
//! - The flush costs one flag test when nothing was inserted since the last GC (the GC-stress
//!   mode collects at every allocation), else one store per entry. A new table costs no
//!   store: it is zeroed memory ([`StubCache::new`]).
//! - T1 text reads the entries itself (`layout::CX_STUB_LOADS`, the `layout::STUB_*` facts; the end of
//!   this file) and writes none. A routine of T1 text is no GC point, so the flush rule holds for it.

use core::cell::Cell;

use ep9_heap::Heap;

use crate::runtime::Runtime;

/// The operations with their own entries (the high half of an entry's key; never 0, so an
/// empty entry matches nothing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Op {
    /// A named load (0x21, and 0x22 keyed on its lookup start).
    Load = 1,
    /// A named store (0x24 `SetNamedProperty`).
    Store = 2,
    /// CreateDataPropertyOrThrow (0x25 `DefineNamedOwnProperty`).
    Define = 3,
}

/// log2 of the number of entries (a tuning value, H16 "recording policy (gated)"). 10 up to
/// M7-P1; 13 since M7-P1 NAMEDLOAD: on the TS workload (`octane-typescript`, 22 GCs) the
/// load probes that missed went from 363,397 to 69,354 and the store probes that missed from
/// 1,516,355 to 832,815 (`ic-stats`, mac a64): most misses of the 1024-entry table were
/// conflicts, not refills after a GC.
const BITS: u32 = 13;
/// The number of entries (192 KiB per isolate).
pub(crate) const ENTRIES: usize = 1 << BITS;

/// One entry. An empty entry has key 0 (a new table is all zeros, [`StubCache::new`]).
struct Entry {
    /// `op << 32 | ShapeId` of the receiver shape.
    key: Cell<u64>,
    /// The name (an atom's Value bits).
    name: Cell<u64>,
    /// The handler (`ic.rs`).
    handler: Cell<u64>,
}

/// The isolate's stub cache (`Runtime::stub_cache`). The heap's weak source shares the table
/// and the flags.
pub(crate) struct StubCache {
    /// A fixed-size array, so the masked index needs no bounds check on the hit path.
    entries: EntriesRef,
    /// The flag of `entries` (`Lean::base_used`: true if an entry was inserted since the last
    /// flush), and (car 3 MEGA-LEAN) the lean regions with their own flag. In this merge head
    /// every insert goes to the lean regions ([`LEAN`]), so `entries` stays empty and a probe
    /// of it misses; it never answers wrong (rule S-5 of the car 3 design). One pointer, as the
    /// flag `Rc` of the base was:
    /// `StubCache`, and so the `Runtime` field offsets that the handlers read, keep their size.
    lean: LeanRef,
}

impl StubCache {
    /// The empty cache of a new isolate; registers the flush with `heap` (a weak source, which
    /// runs in every collection). Not a GC point.
    pub(crate) fn new(heap: &Heap) -> StubCache {
        // Zeroed memory is the empty table (every word of an empty entry is 0), so a new
        // isolate writes no entry: `ep9_mem::Pages` gives zero pages and keeps them warm across
        // isolates in turn without growing glibc's brk arena (M7-P1 NAMEDLOAD: 8192 entries).
        let entries = EntriesRef::new_zeroed();
        let lean = Lean::empty();
        // One weak source empties both tables (each only if its flag is set; no arm test).
        let (e, l) = (entries.clone(), lean.clone());
        heap.add_weak_source(move |_| {
            #[cfg(feature = "ic-stats")]
            lean_stats::gc();
            flush(&e, &l.base_used);
            l.flush();
        });
        StubCache { entries, lean }
    }

    /// The number of entries in use, in the table of today and in the lean regions (tests).
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.len_base() + self.lean.len()
    }

    /// The number of entries in use in the table of today (`entries`; tests).
    #[cfg(test)]
    pub(crate) fn len_base(&self) -> usize {
        self.entries.iter().filter(|e| e.key.get() != 0).count()
    }

    /// The number of entries in use in the lean regions, primary and victim (tests).
    #[cfg(test)]
    pub(crate) fn len_lean(&self) -> usize {
        self.lean.len()
    }
}

/// Empties every entry if one was inserted since the last flush.
fn flush(entries: &EntriesRef, used: &Cell<bool>) {
    if !used.replace(false) {
        return;
    }
    entries.block().ever_used.set(true);
    for e in entries.iter() {
        e.key.set(0);
    }
}

#[inline(always)]
fn entry_key(op: Op, id: u32) -> u64 {
    (u64::from(op as u8) << 32) | u64::from(id)
}

/// The entry index of (op, ShapeId, name). ShapeIds are 8-byte aligned offsets in the shape
/// region and atoms 8-byte aligned cell addresses, so both drop their low 3 bits first.
#[inline(always)]
fn index(op: Op, id: u32, name: u64) -> usize {
    let h = (id >> 3) ^ ((name as u32) >> 3).rotate_left(11) ^ (u32::from(op as u8) << 29);
    (h.wrapping_mul(0x9E37_79B1) >> (32 - BITS)) as usize
}

/// The handler of the entry for (`op`, ShapeId `id`, `name`), or `None`. Called from the miss
/// paths `ic::mega_load`, `ic::handler_mega_load` (the 0x21 cold body), `ic::handler_mega_store`
/// (the 0x24 and 0x25 cold bodies, M8-P0 TS-STORE) and `ic::mega_store`; the one-byte 0x21,
/// 0x24 and 0x25 fast bodies probe through [`probe_at`] (M10 LEVER-12, M10-P2). Never
/// allocates, never calls. A ShapeId of 0 (a string, a symbol or a BigInt) never matches.
#[inline(always)]
pub(crate) fn probe(rt: &Runtime, op: Op, id: u32, name: u64) -> Option<u64> {
    #[cfg(test)]
    count_probe();
    let e = &rt.stub_cache.entries[index(op, id, name)];
    (e.key.get() == entry_key(op, id) && e.name.get() == name).then(|| e.handler.get())
}

/// Puts `handler` in the entry for (`op`, ShapeId `id`, `name`), in place of what that entry
/// held. `id` is the ShapeId of a fast shape (not 0) and `handler` a handler that the hit path
/// of `op` runs (not `SLOW`). Called from `ic::record` on a megamorphic entry, after its last
/// allocation. Not a GC point.
pub(crate) fn insert(rt: &Runtime, op: Op, id: u32, name: u64, handler: u64) {
    debug_assert!(id != 0);
    let c = &rt.stub_cache;
    let e = &c.entries[index(op, id, name)];
    e.key.set(entry_key(op, id));
    e.name.set(name);
    e.handler.set(handler);
    c.entries.block().ever_used.set(true);
    c.lean.base_used.set(true);
}

/// The entry index of (`op`, ShapeId `id`, `name`) for [`probe_at`] (below [`ENTRIES`]).
#[inline(always)]
pub(crate) fn index_of(op: Op, id: u32, name: u64) -> usize {
    index(op, id, name)
}

/// [`probe`] in two steps, for the 0x21 fast body (`ic::mega_fast`, M10 LEVER-12 NAMED-MISS)
/// and the 0x24, 0x25 ones (`ic::mega_store_fast`, M10-P2): the handler of entry `i` =
/// [`index_of`] (`op`, `id`, `name`) if it is the entry for them. The fast body reads the
/// runtime pointer after the index, so on x86-64 the pointer is not live during the hash, and
/// here the entry address is one register (an empty `asm!` block), so the table base and the
/// index are not live beside the key compare (one more live value is an entry save).
#[inline(always)]
pub(crate) fn probe_at(rt: &Runtime, i: usize, op: Op, id: u32, name: u64) -> Option<u64> {
    #[cfg(test)]
    count_probe();
    let mut e: *const Entry = &rt.stub_cache.entries[i];
    // SAFETY: the block has no instructions and gives `e` back unchanged. It reads and writes
    // no memory (`nomem`): it only hides the value of `e` from LLVM.
    #[allow(clippy::pointers_in_nomem_asm_block)]
    unsafe {
        core::arch::asm!("/* {0} */", inout(reg) e, options(pure, nomem, nostack, preserves_flags))
    };
    // SAFETY: `e` is the address of entry `i` of the live table.
    let e = unsafe { &*e };
    (e.key.get() == entry_key(op, id) && e.name.get() == name).then(|| e.handler.get())
}

#[cfg(test)]
thread_local! {
    /// Tests (M10 LEVER-12 Codex nm-r1 F1): the probes ([`probe`], [`probe_at`]) on this thread,
    /// so a test can count the probes of one load.
    pub(crate) static PROBES: Cell<u32> = const { Cell::new(0) };
}

/// Counts one probe ([`PROBES`]).
#[cfg(test)]
fn count_probe() {
    PROBES.with(|c| c.set(c.get() + 1));
}

// ---- car 3 MEGA-LEAN (the read head; car 3 design 2.1 rule S, 3.4, 3.5) ----------------------
// At the file end: no line above moves.
//
//  StubCache::lean (one allocation per isolate, zeroed: a new isolate writes no entry)
//  +------------------------------------+------------------------------------+
//  | primary, load    2048 x 32 B       | primary, store + define 2048 x 32 B |  the handlers probe here:
//  +------------------------------------+------------------------------------+  1 entry, 1 cache line
//  | victim, load     1024 x 32 B       | victim, store + define  1024 x 32 B |  only `probe_full` reads
//  +------------------------------------+------------------------------------+  these (out of line)
//
//  index  = h & 2047, h = (a ^ a >> 11) + (b ^ b >> 11), a = ShapeId >> 3, b = (name as u32) >> 3
//  victim = (x ^ x >> 10 ^ x >> 20) & 1023, x = a ^ rotl(b, 11)
//  (no multiply; the census picks A1 = `as`, A2 = class P3 of car 3 step A. The victim index is
//  not from h: two cases in one primary entry have the same low 11 bits of h, and on the built
//  code the bits of h above them take few values, so most cases that an insert moved to the
//  victim table lost their slot there at once: ep9-arm64 octane-typescript, ic-stats)
//
// The op picks the region (a constant in each handler) and stays in the key, so a Store entry
// never answers a Define. Every entry of both regions is emptied at every GC (H16 safety rule).

/// The merge head: the lean stub cache is always on (the car 3 read head read the bit
/// `MEGA_LEAN` of the arm here). The table of today (`StubCache::entries`) stays, empty: no
/// insert writes it, so a probe of it misses (rule S-5 of the car 3 design).
const LEAN: bool = true;

/// log2 of the primary entries per region (class P3: 2048 load + 2048 store and define).
const LEAN_BITS: u32 = 11;
/// The primary entries per region.
pub(crate) const LEAN_ENTRIES: usize = 1 << LEAN_BITS;
/// log2 of the victim entries per region.
const VICTIM_BITS: u32 = 10;
/// The victim entries per region.
pub(crate) const VICTIM_ENTRIES: usize = 1 << VICTIM_BITS;

/// One lean entry: the 3 words of [`Entry`] in 32 B at a 32-byte boundary, so a probe reads
/// one cache line (a 24-byte entry crosses a 64-byte line in 2 of each 8 entries). An empty
/// entry has key 0.
#[repr(C, align(32))]
struct LeanEntry {
    /// `op << 32 | ShapeId` of the receiver shape ([`entry_key`]).
    key: Cell<u64>,
    /// The name (an atom's Value bits).
    name: Cell<u64>,
    /// The handler (`ic.rs`).
    handler: Cell<u64>,
}

const _: () = assert!(size_of::<LeanEntry>() == 32 && align_of::<LeanEntry>() == 32);

impl LeanEntry {
    #[inline(always)]
    fn holds(&self, key: u64, name: u64) -> bool {
        self.key.get() == key && self.name.get() == name
    }

    #[inline(always)]
    fn set(&self, key: u64, name: u64, handler: u64) {
        self.key.set(key);
        self.name.set(name);
        self.handler.set(handler);
    }
}

/// The lean tables of an isolate ([`StubCache`] field `lean`): per region (0 = load, 1 = store
/// and define) a primary table and a victim table, and the flag of the flush; and the flag of
/// the table of today.
#[repr(C)]
struct Lean {
    primary: [[LeanEntry; LEAN_ENTRIES]; 2],
    victim: [[LeanEntry; VICTIM_ENTRIES]; 2],
    /// True if an entry of the lean regions was inserted since the last flush.
    used: Cell<bool>,
    /// True if an entry of `StubCache::entries` (the table of today) was inserted since the
    /// last flush.
    base_used: Cell<bool>,
    /// The state of [`turn`].
    turn: Cell<u32>,
    /// True if any entry of `primary` or `victim` was ever written (even if later flushed, since
    /// `flush` clears only `key` and leaves `name` and `handler` non-zero).
    ever_used: Cell<bool>,
}

impl Lean {
    /// The empty tables: zeroed memory (every word of an empty entry and the flag are 0).
    fn empty() -> LeanRef {
        // The memory comes from `ep9_mem::Pages` zeroed, so no page is written here.
        LeanRef::new_zeroed()
    }

    /// Empties every entry of both regions (primary and victim) if one was inserted since the
    /// last flush. A swap ([`Lean::find`]) only moves entries, so it needs no flag.
    fn flush(&self) {
        if !self.used.replace(false) {
            return;
        }
        self.ever_used.set(true);
        for e in self
            .primary
            .iter()
            .flatten()
            .chain(self.victim.iter().flatten())
        {
            e.key.set(0);
        }
    }

    /// The number of entries in use (tests).
    #[cfg(test)]
    fn len(&self) -> usize {
        let p = self.primary.iter().flatten();
        p.chain(self.victim.iter().flatten())
            .filter(|e| e.key.get() != 0)
            .count()
    }

    /// The handler for (`op`, ShapeId `id`, `name`): the primary entry, then the victim entry.
    /// A victim hit moves the entry to its primary entry (the next probe in a handler hits)
    /// and the old primary entry to its own victim slot. Moves entries only: no allocation, no
    /// call, not a GC point.
    fn find(&self, op: Op, id: u32, name: u64) -> Option<u64> {
        let (r, key) = (region(op), entry_key(op, id));
        let p = &self.primary[r][index_lean(id, name)];
        if p.holds(key, name) {
            return Some(p.handler.get());
        }
        let v = &self.victim[r][victim_index(id, name)];
        if !v.holds(key, name) {
            return None;
        }
        let h = v.handler.get();
        let (ok, on, oh) = (p.key.get(), p.name.get(), p.handler.get());
        v.key.set(0);
        p.set(key, name, h);
        if ok != 0 {
            let w = &self.victim[r][victim_index(ok as u32, on)];
            #[cfg(feature = "ic-stats")]
            if w.key.get() != 0 {
                lean_stats::lost(r);
            }
            w.set(ok, on, oh);
        }
        #[cfg(test)]
        VICTIM_HITS.with(|c| c.set(c.get() + 1));
        #[cfg(feature = "ic-stats")]
        lean_stats::victim_hit(r);
        Some(h)
    }

    /// Puts `handler` in the primary entry for (`op`, ShapeId `id`, `name`). The old primary
    /// entry, if it holds another case, goes to its own victim slot (in place of what that
    /// slot held); a copy of this case in its victim slot is emptied, so a case is in one
    /// entry at most. Not a GC point.
    fn insert(&self, op: Op, id: u32, name: u64, handler: u64) {
        debug_assert!(id != 0);
        let (r, key) = (region(op), entry_key(op, id));
        let p = &self.primary[r][index_lean(id, name)];
        let v = &self.victim[r][victim_index(id, name)];
        if v.holds(key, name) {
            v.key.set(0);
        }
        let (ok, on, oh) = (p.key.get(), p.name.get(), p.handler.get());
        if ok != 0 && (ok != key || on != name) {
            let w = &self.victim[r][victim_index(ok as u32, on)];
            #[cfg(feature = "ic-stats")]
            lean_stats::displaced(r, w.key.get() != 0);
            w.set(ok, on, oh);
        }
        p.set(key, name, handler);
        self.used.set(true);
        self.ever_used.set(true);
    }

    /// The handler of (`op`, `id`, `name`) without a swap (tests: [`peek`]).
    #[cfg(test)]
    fn get(&self, op: Op, id: u32, name: u64) -> Option<u64> {
        let (r, key) = (region(op), entry_key(op, id));
        let p = &self.primary[r][index_lean(id, name)];
        let v = &self.victim[r][victim_index(id, name)];
        [p, v]
            .into_iter()
            .find(|e| e.holds(key, name))
            .map(|e| e.handler.get())
    }
}

/// The region of `op`: 0 for loads, 1 for stores and defines (a constant in each handler).
#[inline(always)]
fn region(op: Op) -> usize {
    usize::from(op != Op::Load)
}

/// The lean hash of (ShapeId `id`, `name`): no multiply (car 3 census pick A1 `as`):
/// `(a ^ a >> 11) + (b ^ b >> 11)` with `a = id >> 3`, `b = (name as u32) >> 3`, computed as
/// `((id ^ id >> 11) >> 3) + ((n ^ n >> 11) >> 3)` (the same value: a logical shift of a xor
/// is the xor of the shifts). Each term then needs one scratch register beside its input.
/// LLVM folds a shift of a xor with a shifted operand back to 2 shifts of the input
/// (`(x >> 3) ^ (x >> 14)`), and that form held 3 scratch values at once in the fast bodies:
/// on x86-64 one more callee-saved register saved on entry than the base handlers (rule 81,
/// car 3 flag F1). So [`fold`] hides each xor from LLVM before its shift.
#[inline(always)]
fn lean_hash(id: u32, name: u64) -> u32 {
    (fold(id) >> 3).wrapping_add(fold(name as u32) >> 3)
}

/// `x ^ x >> LEAN_BITS` behind an empty `asm!` block (no instructions; it gives the value
/// back unchanged), so LLVM cannot fold the shift of [`lean_hash`] into it. The block takes a
/// full register (a `u64`, the form of the blocks of [`probe_at`]); a 32-bit operation
/// already clears the high half there, so the widening costs no instruction.
#[inline(always)]
fn fold(x: u32) -> u32 {
    let mut f = u64::from(x ^ (x >> LEAN_BITS));
    // SAFETY: the block has no instructions and gives `f` back unchanged. It reads and writes
    // no memory (`nomem`).
    unsafe {
        core::arch::asm!("/* {0} */", inout(reg) f, options(pure, nomem, nostack, preserves_flags))
    };
    f as u32
}

/// The primary index of (ShapeId `id`, `name`) in its region (below [`LEAN_ENTRIES`]).
#[inline(always)]
pub(crate) fn index_lean(id: u32, name: u64) -> usize {
    (lean_hash(id, name) & (LEAN_ENTRIES as u32 - 1)) as usize
}

/// The victim index of (ShapeId `id`, `name`) in its region (below [`VICTIM_ENTRIES`]): another
/// mix of the 2 inputs than [`lean_hash`] (a xor of the ShapeId and the rotated name, folded
/// twice), so the cases of one primary entry spread over the victim table. Only the runtime
/// probe and the insert compute it (out of line).
#[inline(always)]
fn victim_index(id: u32, name: u64) -> usize {
    let x = (id >> 3) ^ ((name as u32) >> 3).rotate_left(11);
    ((x ^ (x >> VICTIM_BITS) ^ (x >> (2 * VICTIM_BITS))) & (VICTIM_ENTRIES as u32 - 1)) as usize
}

/// The lean form of [`probe_at`] (the V forms with bit 0 of `ic::mega_fast_k` and
/// `ic::mega_store_fast_k`): the handler of primary entry `i` = [`index_lean`] (`id`, `name`)
/// of the region of `op`, if it is the entry for them. The same 2 compares and the same empty
/// `asm!` block as [`probe_at`]; the entry address is the region base + `i << 5`. Never
/// allocates, never calls.
#[inline(always)]
pub(crate) fn probe_at_lean(rt: &Runtime, i: usize, op: Op, id: u32, name: u64) -> Option<u64> {
    #[cfg(test)]
    count_probe();
    let mut e: *const LeanEntry = &rt.stub_cache.lean.primary[region(op)][i];
    // SAFETY: as in `probe_at`: no instructions, `e` comes back unchanged, no memory access.
    #[allow(clippy::pointers_in_nomem_asm_block)]
    unsafe {
        core::arch::asm!("/* {0} */", inout(reg) e, options(pure, nomem, nostack, preserves_flags))
    };
    // SAFETY: `e` is the address of entry `i` of the live region.
    let e = unsafe { &*e };
    e.holds(entry_key(op, id), name).then(|| e.handler.get())
}

/// The lean form of [`probe`] in a handler (the lean `_cold` handlers of 0x24 and 0x25,
/// through `ic::handler_mega_store_k`): the primary entry only, as the fast bodies. Never
/// allocates, never calls.
#[inline(always)]
pub(crate) fn probe_lean(rt: &Runtime, op: Op, id: u32, name: u64) -> Option<u64> {
    #[cfg(test)]
    count_probe();
    let e = &rt.stub_cache.lean.primary[region(op)][index_lean(id, name)];
    e.holds(entry_key(op, id), name).then(|| e.handler.get())
}

/// The probe of the runtime calls (`ic::mega_load`, `ic::mega_store`) and of the prefixed
/// cold bodies (`ic::prefixed_mega_load`, `ic::prefixed_mega_store`): the lean primary entry,
/// then its victim entry, with the swap ([`Lean::find`]) ([`LEAN`]; the car 3 read head took
/// [`probe`] in the arms without the bit `MEGA_LEAN`). Out of line, so no handler holds the
/// victim probe. Never allocates, never calls JS.
#[inline(never)]
pub(crate) fn probe_full(rt: &Runtime, op: Op, id: u32, name: u64) -> Option<u64> {
    if LEAN {
        #[cfg(test)]
        count_probe();
        rt.stub_cache.lean.find(op, id, name)
    } else {
        probe(rt, op, id, name)
    }
}

/// The insert of `ic::stub_insert`: the lean insert (the old primary entry goes to its victim
/// slot, [`Lean::insert`]) ([`LEAN`]; the car 3 read head took [`insert`] in the arms without
/// the bit `MEGA_LEAN`). Out of line; `ic::record` calls it on a megamorphic entry only. Not a
/// GC point.
#[inline(never)]
pub(crate) fn insert_rt(rt: &Runtime, op: Op, id: u32, name: u64, handler: u64) {
    #[cfg(feature = "ic-stats")]
    lean_stats::insert(region(op));
    if LEAN {
        rt.stub_cache.lean.insert(op, id, name, handler);
    } else {
        insert(rt, op, id, name, handler);
    }
}

/// Tests: the entry for (`op`, ShapeId `id`, `name`) that the probe of a handler reads (the
/// lean primary entry, [`LEAN`]; else [`probe`]): a
/// fast-body probe hits exactly when this is `Some`. Counts one probe, as [`probe`].
#[cfg(test)]
pub(crate) fn peek_primary(rt: &Runtime, op: Op, id: u32, name: u64) -> Option<u64> {
    if LEAN {
        probe_lean(rt, op, id, name)
    } else {
        probe(rt, op, id, name)
    }
}

/// Tests: the entry for (`op`, ShapeId `id`, `name`) anywhere in the table that the runtime
/// call reads (with [`LEAN`], the primary or the victim entry, with no swap; else
/// [`probe`]): the runtime call ([`probe_full`]) answers exactly when this is `Some`. Counts
/// one probe, as [`probe`].
#[cfg(test)]
pub(crate) fn peek(rt: &Runtime, op: Op, id: u32, name: u64) -> Option<u64> {
    if LEAN {
        count_probe();
        rt.stub_cache.lean.get(op, id, name)
    } else {
        probe(rt, op, id, name)
    }
}

/// Tests: the index that a handler probes for (`op`, ShapeId `id`, `name`) ([`index_lean`]
/// with [`LEAN`], else [`index_of`]): two cases with one
/// index (and one op) share the entry.
#[cfg(test)]
pub(crate) fn index_now(op: Op, id: u32, name: u64) -> usize {
    if LEAN {
        index_lean(id, name)
    } else {
        index_of(op, id, name)
    }
}

/// Tests: the victim index of (ShapeId `id`, `name`).
#[cfg(test)]
pub(crate) fn victim_index_of(id: u32, name: u64) -> usize {
    victim_index(id, name)
}

/// Tests: a lean table of its own (no isolate, no flush source), for the unit tests of the
/// lean form: (insert, find, get, flush, len).
#[cfg(test)]
pub(crate) struct LeanForTest(LeanRef);

#[cfg(test)]
impl LeanForTest {
    pub(crate) fn new() -> LeanForTest {
        LeanForTest(Lean::empty())
    }
    pub(crate) fn insert(&self, op: Op, id: u32, name: u64, handler: u64) {
        self.0.insert(op, id, name, handler);
    }
    pub(crate) fn find(&self, op: Op, id: u32, name: u64) -> Option<u64> {
        self.0.find(op, id, name)
    }
    pub(crate) fn get(&self, op: Op, id: u32, name: u64) -> Option<u64> {
        self.0.get(op, id, name)
    }
    /// The primary entry only (the probe of a handler).
    pub(crate) fn primary(&self, op: Op, id: u32, name: u64) -> Option<u64> {
        let e = &self.0.primary[region(op)][index_lean(id, name)];
        e.holds(entry_key(op, id), name).then(|| e.handler.get())
    }
    pub(crate) fn flush(&self) {
        self.0.flush();
    }
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: the victim hits of [`Lean::find`] on this thread (each one a swap).
    pub(crate) static VICTIM_HITS: Cell<u32> = const { Cell::new(0) };
}

/// The counts of the lean regions with feature `ic-stats` (car 3 MEGA-LEAN; the information
/// lines of the B2 count line, car 3 design 6.4): the collections (each one flushes), the
/// inserts per region (both arms), and in the arms with the bit `MEGA_LEAN` the victim hits
/// (each one a swap in the runtime call) and the inserts that moved an old primary entry to its
/// victim slot, and the cases lost from a victim slot (an insert or a swap put another case
/// there). One line `ep9 ic-stats: stub-cache gc=..` at the end of the thread.
#[cfg(feature = "ic-stats")]
mod lean_stats {
    use core::cell::Cell;

    struct Counters {
        gc: Cell<u64>,
        insert: [Cell<u64>; 2],
        victim_hit: [Cell<u64>; 2],
        displaced: [Cell<u64>; 2],
        overwrote: [Cell<u64>; 2],
    }

    impl Drop for Counters {
        fn drop(&mut self) {
            let g = |c: &[Cell<u64>; 2]| (c[0].get(), c[1].get());
            let (il, is) = g(&self.insert);
            let (vl, vs) = g(&self.victim_hit);
            let (dl, ds) = g(&self.displaced);
            let (ol, os) = g(&self.overwrote);
            eprintln!(
                "ep9 ic-stats: stub-cache gc={} insert load={il} store={is} lean victim-hit load={vl} store={vs} displaced load={dl} store={ds} victim-overwritten load={ol} store={os}",
                self.gc.get()
            );
        }
    }

    std::thread_local! {
        static C: Counters = const {
            Counters {
                gc: Cell::new(0),
                insert: [Cell::new(0), Cell::new(0)],
                victim_hit: [Cell::new(0), Cell::new(0)],
                displaced: [Cell::new(0), Cell::new(0)],
                overwrote: [Cell::new(0), Cell::new(0)],
            }
        };
    }

    fn add(f: impl FnOnce(&Counters) -> &Cell<u64>) {
        C.with(|c| {
            let x = f(c);
            x.set(x.get() + 1);
        });
    }

    /// One collection (the weak source of the stub cache ran).
    pub(super) fn gc() {
        add(|c| &c.gc);
    }

    /// One insert of region `r` (`insert_rt`, both arms).
    pub(super) fn insert(r: usize) {
        add(|c| &c.insert[r]);
    }

    /// One victim hit of region `r` (the runtime probe, then a swap).
    pub(super) fn victim_hit(r: usize) {
        add(|c| &c.victim_hit[r]);
    }

    /// One lean insert of region `r` that moved the old primary entry to its victim slot;
    /// `lost`: that slot held another case.
    pub(super) fn displaced(r: usize, lost: bool) {
        add(|c| &c.displaced[r]);
        if lost {
            self::lost(r);
        }
    }

    /// One case of region `r` lost from its victim slot (an insert or a swap put another case
    /// there).
    pub(super) fn lost(r: usize) {
        add(|c| &c.overwrote[r]);
    }
}

// ---- E8 PRIVATE-NAME-IC: the operations of private names (rules: `ic/private.rs`) ------------
// At the file end: no line above moves. The entries live in the lean regions beside the named
// ones and leave with them at every GC. `find_private` and `insert_private` are `Lean::find` and
// `Lean::insert` for a `PrivateOp` code.

/// The operations of private names (`#x`) with their own entries: the high half of an entry's
/// key, as [`Op`], whose codes they do not use. The name of such an entry is the private symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum PrivateOp {
    /// `o.#x`, the brand check of a private method or accessor, a true `#x in o`; own `o[symbol]`.
    Load = 4,
    /// `o.#x = v`.
    Store = 5,
    /// The add of a private field or brand to an object.
    Define = 6,
    /// `o[k]` with an atom `k`, which is the name of the entry: an own data property, one of a
    /// prototype, or a missing one (the handlers of a named load, `ic::load_lean`).
    Name = 7,
}

const _: () = assert!(
    PrivateOp::Load as u8 > Op::Define as u8
        && Op::Define as u8 > Op::Store as u8
        && Op::Store as u8 > Op::Load as u8
);

impl PrivateOp {
    /// The region of the operation: loads in 0, stores and defines in 1 ([`region`]).
    #[inline(always)]
    fn region(self) -> usize {
        usize::from(matches!(self, PrivateOp::Store | PrivateOp::Define))
    }

    /// The key word of the entries for the operation on ShapeId `id`.
    #[inline(always)]
    fn key(self, id: u32) -> u64 {
        (u64::from(self as u8) << 32) | u64::from(id)
    }
}

/// The handler of (`op`, ShapeId `id`, the private symbol `name`): the primary entry, then the
/// victim entry, with the swap of [`Lean::find`]. For the runtime calls. An `id` of 0 finds
/// nothing. Never allocates, never calls JS, not a GC point.
pub(crate) fn find_private(rt: &Runtime, op: PrivateOp, id: u32, name: u64) -> Option<u64> {
    let (t, r, key) = (&*rt.stub_cache.lean, op.region(), op.key(id));
    let p = &t.primary[r][index_lean(id, name)];
    if p.holds(key, name) {
        return Some(p.handler.get());
    }
    let v = &t.victim[r][victim_index(id, name)];
    if !v.holds(key, name) {
        return None;
    }
    let h = v.handler.get();
    let (ok, on, oh) = (p.key.get(), p.name.get(), p.handler.get());
    v.key.set(0);
    p.set(key, name, h);
    if ok != 0 {
        let w = &t.victim[r][victim_index(ok as u32, on)];
        #[cfg(feature = "ic-stats")]
        if w.key.get() != 0 {
            lean_stats::lost(r);
        }
        w.set(ok, on, oh);
    }
    #[cfg(test)]
    VICTIM_HITS.with(|c| c.set(c.get() + 1));
    #[cfg(feature = "ic-stats")]
    lean_stats::victim_hit(r);
    Some(h)
}

/// The handler of (`op`, ShapeId `id`, the private symbol `name`) in the primary entry: the probe
/// of the cold handlers of the keyed opcodes (`ic::private::probe_load` and the other 3), as
/// [`probe_lean`]. Never allocates, never calls.
#[inline(always)]
pub(crate) fn probe_private(rt: &Runtime, op: PrivateOp, id: u32, name: u64) -> Option<u64> {
    let e = &rt.stub_cache.lean.primary[op.region()][index_lean(id, name)];
    e.holds(op.key(id), name).then(|| e.handler.get())
}

/// Puts `handler` in the primary entry for (`op`, ShapeId `id`, the private symbol `name`); the
/// old primary entry goes to its victim slot, as in [`Lean::insert`]. `id` is the ShapeId of a
/// fast shape (not 0). Called after the last allocation of a fill. Not a GC point.
pub(crate) fn insert_private(rt: &Runtime, op: PrivateOp, id: u32, name: u64, handler: u64) {
    debug_assert!(id != 0);
    let (t, r, key) = (&*rt.stub_cache.lean, op.region(), op.key(id));
    #[cfg(feature = "ic-stats")]
    lean_stats::insert(r);
    let p = &t.primary[r][index_lean(id, name)];
    let v = &t.victim[r][victim_index(id, name)];
    if v.holds(key, name) {
        v.key.set(0);
    }
    let (ok, on, oh) = (p.key.get(), p.name.get(), p.handler.get());
    if ok != 0 && (ok != key || on != name) {
        let w = &t.victim[r][victim_index(ok as u32, on)];
        #[cfg(feature = "ic-stats")]
        lean_stats::displaced(r, w.key.get() != 0);
        w.set(ok, on, oh);
    }
    p.set(key, name, handler);
    t.used.set(true);
    t.ever_used.set(true);
}

/// Tests: the handler of (`op`, ShapeId `id`, the private symbol `name`) in the primary or the
/// victim entry, with no swap: [`find_private`] answers exactly when this is `Some`.
#[cfg(test)]
pub(crate) fn peek_private(rt: &Runtime, op: PrivateOp, id: u32, name: u64) -> Option<u64> {
    let (t, r, key) = (&*rt.stub_cache.lean, op.region(), op.key(id));
    let p = &t.primary[r][index_lean(id, name)];
    let v = &t.victim[r][victim_index(id, name)];
    [p, v]
        .into_iter()
        .find(|e| e.holds(key, name))
        .map(|e| e.handler.get())
}

/// Tests: empties the whole table, as a GC does (the twin runs of `tests::private_ic`).
#[cfg(test)]
pub(crate) fn flush_for_test(rt: &Runtime) {
    let c = &rt.stub_cache;
    flush(&c.entries, &c.lean.base_used);
    c.lean.flush();
}

/// [`probe_private`] for the `GetKeyedProperty` fast body (`ic::private::fast_load`): the handler of
/// primary entry `i` = [`index_lean`] (`id`, `name`) of the region of `op`, if it is the entry for
/// them. The form of [`probe_at_lean`]. Never allocates, never calls.
#[inline(always)]
pub(crate) fn probe_private_at(
    rt: &Runtime,
    i: usize,
    op: PrivateOp,
    id: u32,
    name: u64,
) -> Option<u64> {
    let mut e: *const LeanEntry = &rt.stub_cache.lean.primary[op.region()][i];
    // SAFETY: as in `probe_at`: no instructions, `e` comes back unchanged, no memory access.
    #[allow(clippy::pointers_in_nomem_asm_block)]
    unsafe {
        core::arch::asm!("/* {0} */", inout(reg) e, options(pure, nomem, nostack, preserves_flags))
    };
    // SAFETY: `e` is the address of entry `i` of the live region.
    let e = unsafe { &*e };
    e.holds(op.key(id), name).then(|| e.handler.get())
}

// ---- T1-STUB: the tables that T1 text reads ----------------------------------------------------
// At the file end: no line above moves.
//
// The shared routines of T1 text (`ep9_baseline` `templates/shared.rs`) do the probe of a handler
// themselves: the primary entry of `index_lean`, then the victim entry of `victim_index`, each with
// the 2 compares. The facts that they bake in are `layout::CX_STUB_LOADS` and the `layout::STUB_*`
// lines. They never write an entry: a victim hit moves nothing.

impl StubCache {
    /// The addresses of the primary entries: the loads, then the stores and defines ([`region`]).
    /// They stay the same as long as the isolate lives.
    pub(crate) fn tables(&self) -> [usize; 2] {
        self.lean
            .primary
            .each_ref()
            .map(|t| t.as_ptr().expose_provenance())
    }
}

/// log2 of the primary entries of a region.
pub(crate) const ENTRIES_LOG2: u32 = LEAN_BITS;
/// log2 of the victim entries of a region.
pub(crate) const VICTIM_LOG2: u32 = VICTIM_BITS;
/// The byte offset of the victim entries of a region from its primary entries.
pub(crate) const VICTIM_AT: [usize; 2] = {
    let from = core::mem::offset_of!(Lean, victim) - core::mem::offset_of!(Lean, primary);
    let (primary, victim) = (
        size_of::<[LeanEntry; LEAN_ENTRIES]>(),
        size_of::<[LeanEntry; VICTIM_ENTRIES]>(),
    );
    [from, from - primary + victim]
};
/// log2 of the size of an entry: its key at 0, its name at 8, its handler at 16.
pub(crate) const ENTRY_LOG2: u32 = size_of::<LeanEntry>().trailing_zeros();
const _: () = {
    use core::mem::offset_of;
    assert!(1 << ENTRY_LOG2 == size_of::<LeanEntry>());
    assert!(offset_of!(LeanEntry, key) == 0 && offset_of!(LeanEntry, name) == 8);
    assert!(offset_of!(LeanEntry, handler) == 16);
};

// ---- which keyed names get a case (KEYED-NAME) --------------------------------------------------
// At the file end: no line above moves.
//
// `o[k]` can have a new pair of a shape and a name in each run, or more pairs than the table has
// entries. If each miss wrote its case, such a program would pay for all of them and hit none. So a miss
// writes only in 1 of 2^n runs where it costs something: a pair that comes often soon has its case, and
// the others pay for a step of a counter.

/// log2 of the misses for each own property that takes an entry in use.
const OWN_TURNS: u32 = 3;
/// log2 of the misses for each case of a prototype or of a missing name: it needs a new cell and a second
/// walk, about as much as 2 misses.
const CHAIN_TURNS: u32 = 5;

/// True in 1 of 2^`log2` calls, in an order with no short period. (With a plain counter a loop over 32
/// names would give each turn to the same name, also to one that can have no case.) Not a GC point.
#[inline(always)]
fn turn(rt: &Runtime, log2: u32) -> bool {
    #[cfg(test)]
    if let Some(all) = TURNS.get() {
        return all;
    }
    let t = &rt.stub_cache.lean.turn;
    let x = t.get().wrapping_mul(0x915F_77F5).wrapping_add(0x9E37_79B9);
    t.set(x);
    x >> (32 - log2) == 0
}

/// True if the own property `name` of the objects with the ShapeId `id` may get its `Name` case now: its
/// primary entry is empty, or it is its turn. Not a GC point.
#[inline(always)]
pub(crate) fn takes_own_name(rt: &Runtime, id: u32, name: u64) -> bool {
    let e = &rt.stub_cache.lean.primary[0][index_lean(id, name)];
    e.key.get() == 0 || turn(rt, OWN_TURNS)
}

/// True if it is the turn of a `Name` case with a handler cell. Not a GC point.
#[inline(always)]
pub(crate) fn takes_chain_name(rt: &Runtime) -> bool {
    turn(rt, CHAIN_TURNS)
}

#[cfg(test)]
thread_local! {
    /// Tests: the answer of each [`turn`] on this thread, if there is one.
    pub(crate) static TURNS: Cell<Option<bool>> = const { Cell::new(None) };
}

// ---- the memory of the stub tables --------------------------------------------------------------
// At the file end: no line above moves.
//
// Both `StubCache::entries` (192 KiB) and `StubCache::lean` (192 KiB, 128-byte aligned) come from
// `ep9_mem::Pages`: zeroed on first touch, recycled cleanly across isolates in turn without growing
// glibc's brk heap past its trim threshold.

use core::ptr::NonNull;
use std::alloc::{Layout, handle_alloc_error};

/// A block of [`EntriesRef`]: refcount header then the 8,192-entry table.
#[repr(C)]
struct EntriesBlock {
    owners: Cell<usize>,
    ever_used: Cell<bool>,
    start: Cell<*mut u8>,
    entries: [Entry; ENTRIES],
}

/// A shared reference to the 8,192-entry stub table, as an `Rc<[Entry; ENTRIES]>`: 1 pointer, 1 thread.
struct EntriesRef(NonNull<EntriesBlock>);

impl EntriesRef {
    const ALIGN: usize = if align_of::<ep9_mem::Pages>() > align_of::<EntriesBlock>() {
        align_of::<ep9_mem::Pages>()
    } else {
        align_of::<EntriesBlock>()
    };
    const HEAD: usize = size_of::<ep9_mem::Pages>().next_multiple_of(align_of::<EntriesBlock>());
    const TOTAL: usize = Self::HEAD + size_of::<EntriesBlock>();

    fn new_zeroed() -> EntriesRef {
        let Some(pages) = ep9_mem::Pages::new(Self::TOTAL, Self::ALIGN, 0) else {
            handle_alloc_error(Layout::from_size_align(Self::TOTAL, Self::ALIGN).expect("layout"));
        };
        let start = pages.as_ptr().as_ptr();
        // SAFETY: `start` is aligned to `ALIGN >= align_of::<Pages>()` and has `TOTAL` zeroed bytes;
        // `HEAD` is a multiple of `align_of::<EntriesBlock>()`, and an all-zero `EntriesBlock` is valid.
        unsafe {
            start.cast::<ep9_mem::Pages>().write(pages);
            let block = start.add(Self::HEAD).cast::<EntriesBlock>();
            let head = &*block;
            head.owners.set(1);
            head.start.set(start);
            EntriesRef(NonNull::from(head))
        }
    }

    #[inline(always)]
    fn block(&self) -> &EntriesBlock {
        // SAFETY: the block lives as long as an owner does, and mutates only through `Cell`s.
        unsafe { self.0.as_ref() }
    }
}

impl Clone for EntriesRef {
    fn clone(&self) -> EntriesRef {
        let owners = &self.block().owners;
        owners.set(owners.get() + 1);
        EntriesRef(self.0)
    }
}

impl Drop for EntriesRef {
    fn drop(&mut self) {
        let block_ptr = self.0.as_ptr();
        // SAFETY: `self` is a live owner until `left == 0`.
        unsafe {
            let left = (*block_ptr).owners.get() - 1;
            (*block_ptr).owners.set(left);
            if left == 0 {
                let ever_used = (*block_ptr).ever_used.get();
                let start = (*block_ptr).start.get();
                let pages = start.cast::<ep9_mem::Pages>().read();
                if ever_used {
                    let len = pages.len();
                    pages.clear_and_recycle(len);
                } else {
                    let head_end = Self::HEAD + core::mem::offset_of!(EntriesBlock, entries);
                    pages.clear_and_recycle(head_end);
                }
            }
        }
    }
}

impl core::ops::Deref for EntriesRef {
    type Target = [Entry; ENTRIES];

    #[inline(always)]
    fn deref(&self) -> &[Entry; ENTRIES] {
        &self.block().entries
    }
}

/// A block of [`LeanRef`]: the head of an `Rc`, then the tables.
#[repr(C)]
struct LeanBlock {
    /// The number of [`LeanRef`]s to the block; it is freed with the last one.
    owners: Cell<usize>,
    /// Start of the [`ep9_mem::Pages`] allocation (holds `Pages` at offset 0).
    start: Cell<*mut u8>,
    lean: Lean,
}

/// A shared reference to the lean tables, as an `Rc<Lean>`: one pointer, one thread.
struct LeanRef(NonNull<LeanBlock>);

impl LeanRef {
    /// The boundary of the tables.
    const LINE: usize = 128;

    const ALIGN: usize = if align_of::<ep9_mem::Pages>() > align_of::<LeanBlock>() {
        align_of::<ep9_mem::Pages>()
    } else {
        align_of::<LeanBlock>()
    };
    const HEAD_MIN: usize = size_of::<ep9_mem::Pages>().next_multiple_of(align_of::<LeanBlock>());
    const TOTAL: usize = Self::HEAD_MIN + Self::LINE + size_of::<LeanBlock>();

    /// Zeroed tables with one owner.
    fn new_zeroed() -> LeanRef {
        let Some(pages) = ep9_mem::Pages::new(Self::TOTAL, Self::ALIGN, 0) else {
            handle_alloc_error(Layout::from_size_align(Self::TOTAL, Self::ALIGN).expect("layout"));
        };
        let start = pages.as_ptr().as_ptr();
        let lean_min = start.addr() + Self::HEAD_MIN + core::mem::offset_of!(LeanBlock, lean);
        let pad = lean_min.wrapping_neg() % Self::LINE;
        let skip = Self::HEAD_MIN + pad;
        // SAFETY: `start` holds `Pages` at offset 0, `skip >= HEAD_MIN` leaves room for `Pages`
        // and places `lean` at a multiple of `LINE` (`skip + size_of::<LeanBlock>() <= TOTAL`).
        // All-zero bytes are a valid `LeanBlock`.
        unsafe {
            start.cast::<ep9_mem::Pages>().write(pages);
            let block = start.add(skip).cast::<LeanBlock>();
            let head = &*block;
            head.owners.set(1);
            head.start.set(start);
            LeanRef(NonNull::from(head))
        }
    }

    #[inline(always)]
    fn block(&self) -> &LeanBlock {
        // SAFETY: the block lives as long as an owner does, and it is only changed through `Cell`s.
        unsafe { self.0.as_ref() }
    }
}

impl Clone for LeanRef {
    fn clone(&self) -> LeanRef {
        let owners = &self.block().owners;
        owners.set(owners.get() + 1);
        LeanRef(self.0)
    }
}

impl Drop for LeanRef {
    fn drop(&mut self) {
        let block_ptr = self.0.as_ptr();
        // SAFETY: `self` is a live owner until `left == 0`.
        unsafe {
            let left = (*block_ptr).owners.get() - 1;
            (*block_ptr).owners.set(left);
            if left == 0 {
                let lean_ptr = core::ptr::addr_of!((*block_ptr).lean);
                let dirty_table = (*lean_ptr).used.get() || (*lean_ptr).ever_used.get();
                let dirty_tail = (*lean_ptr).base_used.get() || (*lean_ptr).turn.get() != 0;
                let start = (*block_ptr).start.get();
                let skip = block_ptr.addr() - start.addr();
                let tail_off = skip
                    + core::mem::offset_of!(LeanBlock, lean)
                    + core::mem::offset_of!(Lean, used);
                let tail_len = size_of::<Lean>() - core::mem::offset_of!(Lean, used);
                let pages = start.cast::<ep9_mem::Pages>().read();
                if dirty_table {
                    let len = pages.len();
                    pages.clear_and_recycle(len);
                } else {
                    let head_end = skip + core::mem::offset_of!(LeanBlock, lean);
                    if !dirty_tail {
                        pages.clear_and_recycle(head_end);
                    } else {
                        let base = pages.as_ptr().as_ptr();
                        base.write_bytes(0, head_end);
                        base.add(tail_off).write_bytes(0, tail_len);
                        let page = ep9_platform::page_size();
                        let touched = (head_end.next_multiple_of(page) + page).min(pages.len());
                        pages.recycle_clean(touched);
                    }
                }
            }
        }
    }
}

impl core::ops::Deref for LeanRef {
    type Target = Lean;

    #[inline(always)]
    fn deref(&self) -> &Lean {
        &self.block().lean
    }
}

const _: () = {
    assert!(size_of::<EntriesRef>() == size_of::<usize>());
    assert!(size_of::<LeanRef>() == size_of::<usize>());
    // The tables stand where an `Rc` had them: the handlers read them at this offset.
    assert!(core::mem::offset_of!(LeanBlock, lean) == 32);
    assert!(LeanRef::LINE.is_multiple_of(align_of::<LeanBlock>()));
    // Tail-only drop clearing assumes `used..end` lies strictly after `victim` inside one
    // `LINE`-aligned chunk (never straddling an OS page boundary).
    assert!(
        core::mem::offset_of!(Lean, used)
            >= core::mem::offset_of!(Lean, victim) + size_of::<[[LeanEntry; VICTIM_ENTRIES]; 2]>()
    );
    assert!(core::mem::offset_of!(Lean, used).is_multiple_of(LeanRef::LINE));
    assert!(size_of::<Lean>() - core::mem::offset_of!(Lean, used) <= LeanRef::LINE);
    assert!(!core::mem::needs_drop::<EntriesBlock>());
    assert!(!core::mem::needs_drop::<LeanBlock>());
};

#[cfg(test)]
mod memory_tests {
    use super::*;

    /// New tables are empty and stand at their boundary; each owner sees the same ones, and they
    /// live until the last owner goes.
    #[test]
    fn the_lean_tables_live_as_long_as_an_owner() {
        let made: Vec<LeanRef> = (0..8).map(|_| Lean::empty()).collect();
        for t in &made {
            let at = core::ptr::from_ref::<Lean>(t).addr();
            assert_eq!(at % LeanRef::LINE, 0);
            assert_eq!(t.len(), 0);
            assert!(!t.used.get() && !t.base_used.get() && t.turn.get() == 0);
            let last = &t.victim[1][VICTIM_ENTRIES - 1];
            assert_eq!((last.name.get(), last.handler.get()), (0, 0));
            assert_eq!(t.block().owners.get(), 1);
        }
        let a = Lean::empty();
        let b = a.clone();
        assert_eq!(a.block().owners.get(), 2);
        // An entry by its place, not by `insert`: the index of a name is `asm!`, and Miri runs this.
        a.primary[0][3].set(8, 64, 7);
        a.used.set(true);
        assert!(core::ptr::eq::<Lean>(&*a, &*b));
        drop(a);
        assert_eq!(b.block().owners.get(), 1);
        let e = &b.primary[0][3];
        assert!(e.holds(8, 64) && e.handler.get() == 7 && b.len() == 1);
        b.flush();
        assert_eq!(b.len(), 0);
    }

    /// Recycling `EntriesRef` and `LeanRef` after writes, flushes, or tail-only updates leaves
    /// every field of the next table all-zero (including `name`, `handler`, `turn`, and flags).
    #[test]
    fn recycled_stub_tables_are_all_zero() {
        // 1. EntriesRef: dirty entries + flush (`key` cleared, `name`/`handler` non-zero) -> drop.
        for _ in 0..3 {
            let e = EntriesRef::new_zeroed();
            for item in e.iter() {
                assert_eq!(
                    (item.key.get(), item.name.get(), item.handler.get()),
                    (0, 0, 0)
                );
            }
            assert!(!e.block().ever_used.get());
            let used = Cell::new(true);
            e[0].key.set(1);
            e[0].name.set(0xAAAA);
            e[0].handler.set(0xBBBB);
            e[ENTRIES - 1].key.set(2);
            e[ENTRIES - 1].name.set(0xCCCC);
            e[ENTRIES - 1].handler.set(0xDDDD);
            flush(&e, &used);
            assert!(!used.get());
            assert!(e.block().ever_used.get());
        }

        // 2. LeanRef: dirty primary + victim + flush + tail fields -> drop.
        for _ in 0..3 {
            let l = Lean::empty();
            for item in l.primary.iter().flatten().chain(l.victim.iter().flatten()) {
                assert_eq!(
                    (item.key.get(), item.name.get(), item.handler.get()),
                    (0, 0, 0)
                );
            }
            assert!(!l.used.get() && !l.base_used.get() && !l.ever_used.get() && l.turn.get() == 0);
            l.primary[0][0].set(1, 0x1111, 0x2222);
            l.victim[1][VICTIM_ENTRIES - 1].set(2, 0x3333, 0x4444);
            l.used.set(true);
            l.base_used.set(true);
            l.turn.set(0x1234_5678);
            l.flush();
            assert!(!l.used.get() && l.ever_used.get());
        }

        // 3. LeanRef: tail-only dirty (`turn != 0`, `base_used == true`, tables untouched) -> drop.
        for _ in 0..3 {
            let l = Lean::empty();
            assert!(!l.used.get() && !l.base_used.get() && !l.ever_used.get() && l.turn.get() == 0);
            l.base_used.set(true);
            l.turn.set(99);
        }
    }
}
