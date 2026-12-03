//! The K side of the car 3 read head (`interp::ops::cx_table`, `interp::ops::k_side`; car 3
//! design 1.3, 2.1, 2.3): the arm picks one of 4 handler sets for the 4 ring opcodes by its
//! bits 0 and 1, the other bits pick nothing, the 28 side handlers are handlers of their own,
//! and every arm gives the answers of arm 0; an arm without the bit `MEGA_LEAN` gives the stub
//! cache hit counts of arm 0 too (an arm with it probes the lean regions, whose conflicts are
//! not those of the table of today: its counts are the tests of `tests::stub_cache`).

use std::collections::HashSet;

use ep9_bytecode::Opcode;
use ep9_platform::set_arm::{BUILT, MEGA_LEAN, NL1};

use super::ic::{Site, T, int, object_prototype, object_with, own};
use super::{config, on_big_stack};

use crate::frame::UNDEFINED;
use crate::ic::{self, State};
use crate::interp::Handler;
use crate::interp::ops::k_side;
use crate::set_arm_init::set_arm_for_test;
use crate::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig};

/// The 4 ring opcodes, in the order of each set's `ENTRIES`.
const RING: [Opcode; 4] = [
    Opcode::GetNamedProperty,
    Opcode::GetNamedPropertyStar,
    Opcode::SetNamedProperty,
    Opcode::DefineNamedOwnProperty,
];

/// Every preset and feedback mode this build runs.
fn presets() -> Vec<ExecOptions> {
    let mut v = vec![
        ExecOptions::jitless(),
        ExecOptions::jitless().feedback(Feedback::FULL),
    ];
    if crate::Preset::JIT.available() {
        v.push(ExecOptions::jit());
        v.push(ExecOptions::jit().feedback(Feedback::ICS_ONLY));
    }
    v
}

fn addr(h: Handler) -> usize {
    h as usize
}

/// The set that `bits` picks for a table of the feedback mode `f`, or `None` (the base).
fn set_of(bits: u8, f: Feedback) -> Option<&'static [(u8, Handler); 4]> {
    let ics = f == Feedback::ICS_ONLY;
    match (bits & NL1 != 0, bits & MEGA_LEAN != 0, ics) {
        (false, false, _) => None,
        (false, true, false) => Some(&k_side::sib_m::ENTRIES),
        (false, true, true) => Some(&k_side::ics_m::ENTRIES),
        (true, false, false) => Some(&k_side::sib_n::ENTRIES),
        (true, false, true) => Some(&k_side::ics_n::ENTRIES),
        (true, true, false) => Some(&k_side::sib_mn::ENTRIES),
        (true, true, true) => Some(&k_side::ics_mn::ENTRIES),
    }
}

/// Each arm value 0x00 to 0x1F, each dispatch and each preset: the table of a new isolate is
/// the base table of its dispatch and feedback mode (`Dispatch::table`), entry for entry, but
/// the 4 ring opcodes, which hold the set of bits 0 and 1 (in that set's order) when one of
/// them is on. Bits 2, 3 and 4 change no entry.
#[test]
fn each_arm_value_picks_the_handler_set_of_its_bits_0_and_1() {
    for &d in Dispatch::ALL {
        for exec in presets() {
            for bits in 0..=BUILT {
                let (cx, base, f) = on_big_stack(move || {
                    set_arm_for_test(bits);
                    let iso = Isolate::new_with(config(d, false), exec).unwrap();
                    let f = crate::exec::feedback_mode(&iso.rt);
                    let cx: Vec<usize> = iso.cx.table.iter().map(|&h| addr(h)).collect();
                    let base: Vec<usize> = d.table(f).iter().map(|&h| addr(h)).collect();
                    (cx, base, f)
                });
                let label = format!("{} {exec:?} arm {bits:02X}", d.name());
                let side = match d {
                    Dispatch::Match | Dispatch::Sibling => set_of(bits, f),
                    #[cfg(feature = "become")]
                    Dispatch::Become => None,
                };
                let mut want = base.clone();
                if let Some(s) = side {
                    for (i, op) in RING.iter().enumerate() {
                        assert_eq!(s[i].0, *op as u8, "{label}: the set order");
                        want[*op as usize] = addr(s[i].1);
                    }
                }
                assert_eq!(cx, want, "{label}");
                for op in RING {
                    let i = op as usize;
                    assert_eq!(cx[i] != base[i], side.is_some(), "{label} {op:?}");
                }
            }
        }
    }
}

/// The 28 side symbols (24 fast handlers, 2 lean `_cold` handlers and their 2 `ics` jumps) are
/// 28 functions, none of them a base handler of the 4 opcodes (fast or `_cold`): LLVM did not
/// merge a side copy with its base handler or with another copy (the comment `asm!` of each).
#[test]
fn the_28_side_handlers_are_28_functions_apart_from_the_base_ones() {
    use crate::interp::{sib_ics, sibling};
    let sets = [
        &k_side::sib_m::ENTRIES,
        &k_side::ics_m::ENTRIES,
        &k_side::sib_n::ENTRIES,
        &k_side::ics_n::ENTRIES,
        &k_side::sib_mn::ENTRIES,
        &k_side::ics_mn::ENTRIES,
    ];
    let mut side: Vec<usize> = sets
        .iter()
        .flat_map(|s| s.iter().map(|e| addr(e.1)))
        .collect();
    side.extend([
        addr(k_side::sib_m::cold::SetNamedProperty),
        addr(k_side::sib_m::cold::DefineNamedOwnProperty),
        addr(k_side::ics_m::cold::SetNamedProperty),
        addr(k_side::ics_m::cold::DefineNamedOwnProperty),
    ]);
    assert_eq!(side.len(), 28);
    let distinct: HashSet<usize> = side.iter().copied().collect();
    assert_eq!(distinct.len(), 28, "a side handler was merged with another");
    let mut base: Vec<usize> = Vec::new();
    for t in [&sibling::TABLE, &sib_ics::TABLE] {
        base.extend(RING.iter().map(|op| addr(t[*op as usize])));
    }
    base.extend([
        addr(sibling::cold::GetNamedProperty),
        addr(sibling::cold::GetNamedPropertyStar),
        addr(sibling::cold::SetNamedProperty),
        addr(sibling::cold::DefineNamedOwnProperty),
        addr(sib_ics::cold::GetNamedProperty),
        addr(sib_ics::cold::GetNamedPropertyStar),
        addr(sib_ics::cold::SetNamedProperty),
        addr(sib_ics::cold::DefineNamedOwnProperty),
    ]);
    for b in base {
        assert!(
            !distinct.contains(&b),
            "a side handler is a base handler ({b:#x})"
        );
    }
}

/// `tests::ic::each` with the arm `bits` on the test thread (set before the isolate is made).
fn each_in_arm(bits: u8, test: fn(IsolateConfig) -> Vec<u64>) -> Vec<Vec<u64>> {
    let mut out = Vec::new();
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            out.push(on_big_stack(move || {
                set_arm_for_test(bits);
                let mut c = config(d, stress);
                c.feedback_threshold = 0;
                c.heap.verify_after_gc = true;
                c.heap.record_conservative_roots = true;
                test(c)
            }));
        }
    }
    out
}

std::thread_local! {
    /// True on a thread of [`ring_values`]: [`counts`] gives zeros.
    static NO_COUNTS: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// The stub cache counts of this thread: the fast-body and cold-body hits of the loads and
/// the stores (`ic.rs` test counters). Without GC stress only (a collection empties the table).
fn counts(stress: bool) -> [u64; 4] {
    if stress || NO_COUNTS.with(|c| c.get()) {
        return [0; 4];
    }
    [
        u64::from(ic::FAST_PROBE_HITS.with(|c| c.get())),
        u64::from(ic::HANDLER_PROBE_HITS.with(|c| c.get())),
        u64::from(ic::FAST_STORE_HITS.with(|c| c.get())),
        u64::from(ic::HANDLER_STORE_HITS.with(|c| c.get())),
    ]
}

/// Megamorphic sites of 0x21 (`a.x`), 0x24 (`a.x = b`, sloppy and strict) and 0x25: each made
/// megamorphic by 5 shapes, then 8 new shapes, each used 3 times (fill, then hits). Returns the
/// loaded values, the stored values read back and the hit counts after each step.
fn ring_run(c: IsolateConfig) -> Vec<u64> {
    let stress = c.heap.gc_stress != 0;
    let mut t = T::new(
        c,
        &[
            Site::Get("x"),
            Site::Set("x", false),
            Site::Define("x"),
            Site::Set("x", true),
        ],
    );
    let p = object_prototype(t.rt());
    let pads = ["a", "b", "c", "d", "e"];
    let mut out = Vec::new();
    let mut kept = Vec::new();
    for i in 0..4 {
        let objs: [u64; 5] = core::array::from_fn(|j| {
            object_with(t.rt(), p, &[(pads[j], int(0)), ("x", int(10 + j as i32))])
        });
        kept.push(t.keep_all(&objs));
        for &o in &objs {
            out.push(t.ok(i, o, int(1)));
        }
        assert_eq!(t.state(i), State::Megamorphic, "site {i}");
    }
    out.extend(counts(stress));
    for k in 0..8 {
        let pad = format!("q{k}");
        let mk = |t: &T| object_with(t.rt(), p, &[(pad.as_str(), int(0)), ("x", int(20 + k))]);
        let objs = [mk(&t), mk(&t), mk(&t)];
        let h = t.keep_all(&objs);
        for &o in &objs {
            out.push(t.ok(0, o, UNDEFINED));
        }
        out.extend(counts(stress));
        for i in 1..4 {
            for (n, &o) in objs.iter().enumerate() {
                let v = int(100 * i as i32 + n as i32);
                out.push(t.ok(i, o, v));
                out.push(own(t.rt(), o, "x").unwrap_or(UNDEFINED));
            }
            out.extend(counts(stress));
        }
        t.release_all(h);
    }
    for h in kept {
        t.release_all(h);
    }
    out
}

/// [`ring_run`] with no counts: the loaded values and the stored values only.
fn ring_values(c: IsolateConfig) -> Vec<u64> {
    NO_COUNTS.with(|n| n.set(true));
    ring_run(c)
}

/// Each arm with a side set, and an arm with the other bits too, gives the loads and the
/// stores of arm 0, in every dispatch, with and without GC stress; an arm without the bit
/// `MEGA_LEAN` gives the stub cache hit counts of arm 0 too.
#[test]
fn every_arm_runs_the_ring_opcodes_with_the_values_of_arm_0() {
    let base = each_in_arm(0x00, ring_run);
    let values = each_in_arm(0x00, ring_values);
    for bits in [
        MEGA_LEAN,
        NL1,
        MEGA_LEAN | NL1,
        BUILT,
        BUILT & !(MEGA_LEAN | NL1),
    ] {
        if bits & MEGA_LEAN != 0 {
            assert_eq!(each_in_arm(bits, ring_values), values, "arm {bits:02X}");
        } else {
            assert_eq!(each_in_arm(bits, ring_run), base, "arm {bits:02X}");
        }
    }
}
