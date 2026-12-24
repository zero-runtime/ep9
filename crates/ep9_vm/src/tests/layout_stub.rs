//! The layout facts of the stub cache for T1 text (the block T1-STUB at the end of `layout.rs`) on a
//! live isolate: a walk that uses the `Cx` words and the `layout::STUB_*` numbers only, as the text of
//! the shared routines does (`ep9_baseline` `Ops::stub_case`, `Ops::stub_victim`), finds what the VM
//! has put in, in the entry where the VM has put it.

use super::{config, isolate, on_big_stack};
use crate::stub_cache::{self, Op, PrivateOp};
use crate::{Dispatch, Isolate, layout};

/// The word at `at`.
fn word(at: usize) -> u64 {
    // SAFETY: the caller names a word of the live stub cache tables or of the live `Cx`.
    unsafe { core::ptr::with_exposed_provenance::<u64>(at).read() }
}

/// The 2 entries of the case (`op`, `id`, `name`) of the loads or of the stores: the first one, then
/// the second one.
fn entries(iso: &Isolate, store: bool, id: u32, name: u64) -> [usize; 2] {
    let (at, victim) = if store {
        (layout::CX_STUB_STORES, layout::STUB_VICTIM_STORES)
    } else {
        (layout::CX_STUB_LOADS, layout::STUB_VICTIM_LOADS)
    };
    let cx = core::ptr::from_ref::<crate::interp::Cx>(&iso.cx).expose_provenance();
    let table = word(cx + at) as usize;
    let (n, name) = (layout::STUB_ENTRIES_LOG2, name as u32);
    let fold = |x: u32| (x ^ (x >> n)) >> 3;
    let first = fold(id).wrapping_add(fold(name)) & ((1 << n) - 1);
    let n = layout::STUB_VICTIM_LOG2;
    let x = (id >> 3) ^ (name >> 3).rotate_left(11);
    let second = (x ^ (x >> n) ^ (x >> (2 * n))) & ((1 << n) - 1);
    let size = layout::STUB_ENTRY_LOG2;
    [
        table + ((first as usize) << size),
        table + victim + ((second as usize) << size),
    ]
}

/// The handler of the entry at `at`, if its 2 words are those of the case.
fn handler(at: usize, op: u32, id: u32, name: u64) -> Option<u64> {
    let key = u64::from(op) << 32 | u64::from(id);
    (word(at) == key && word(at + 8) == name).then(|| word(at + 16))
}

#[test]
fn the_text_finds_the_entries_of_the_stub_cache() {
    on_big_stack(|| {
        let iso = isolate(config(Dispatch::DEFAULT, false));
        let rt = &*iso.rt;
        // Each operation, with its number in the text, and whether it is in the store region.
        type Insert = fn(&crate::runtime::Runtime, u32, u64, u64);
        let rows: [(u32, bool, Insert); 7] = [
            (layout::STUB_OP_LOAD, false, |rt, id, name, h| {
                stub_cache::insert_rt(rt, Op::Load, id, name, h);
            }),
            (layout::STUB_OP_STORE, true, |rt, id, name, h| {
                stub_cache::insert_rt(rt, Op::Store, id, name, h);
            }),
            (layout::STUB_OP_DEFINE, true, |rt, id, name, h| {
                stub_cache::insert_rt(rt, Op::Define, id, name, h);
            }),
            (layout::STUB_OP_SYMBOL_LOAD, false, |rt, id, name, h| {
                stub_cache::insert_private(rt, PrivateOp::Load, id, name, h);
            }),
            (crate::tier::STUB_OP_NAME_LOAD, false, |rt, id, name, h| {
                stub_cache::insert_private(rt, PrivateOp::Name, id, name, h);
            }),
            (layout::STUB_OP_SYMBOL_STORE, true, |rt, id, name, h| {
                stub_cache::insert_private(rt, PrivateOp::Store, id, name, h);
            }),
            (layout::STUB_OP_SYMBOL_DEFINE, true, |rt, id, name, h| {
                stub_cache::insert_private(rt, PrivateOp::Define, id, name, h);
            }),
        ];
        // The handlers here are int32 numbers: nothing runs them, and the table holds no roots.
        let value = |i: u32| crate::frame::int32_bits(i as i32);
        for (op, store, insert) in rows {
            for (i, id) in (0..64u32).map(|i| (i, 0x4_0008 + i * 0x1358)) {
                let name = 0x7fff_0001_2340u64 + u64::from(i) * 0x1_0428;
                stub_cache::flush_for_test(rt);
                let [first, second] = entries(&iso, store, id, name);
                insert(rt, id, name, value(i));
                assert_eq!(handler(first, op, id, name), Some(value(i)), "{op} {i}");
                assert_eq!(handler(second, op, id, name), None, "{op} {i}");
                // Another name with the same first entry pushes the case to its second entry.
                let other = (1..1_000_000u64)
                    .map(|k| name + 8 * k)
                    .find(|&n| entries(&iso, store, id, n)[0] == first)
                    .expect("a name with the same first entry");
                insert(rt, id, other, value(1000 + i));
                assert_eq!(handler(first, op, id, name), None, "{op} {i}");
                assert_eq!(handler(second, op, id, name), Some(value(i)), "{op} {i}");
                // Another shape, another name and another operation find nothing there.
                for (op, id, name) in [(op, id + 8, name), (op, id, name + 8), (op + 1, id, name)] {
                    assert_eq!(handler(second, op, id, name), None);
                }
                // A GC empties the 2 entries.
                stub_cache::flush_for_test(rt);
                assert_eq!(handler(first, op, id, other), None);
                assert_eq!(handler(second, op, id, name), None);
            }
        }
    });
}
