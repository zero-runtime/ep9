//! Car 3 NL-1 stage 1 (its design 4.2, 8): the vector word `FunctionInfo::vector`, a copy of
//! the unit slot value that the K side bodies with bit 1 of `V` read (`ic::entry_fi`: 3
//! dependent loads from fp-4 to a key in place of 4).
//!
//! | design test | here |
//! |---|---|
//! | T-N1 the word is the slot value; UNDEFINED exactly when there is no vector | [`vector_of`] (every state check of `tests::feedback`), [`the_word_is_the_unit_slot_value_before_and_after_each_vector`] |
//! | T-N2 host and stub infos hold UNDEFINED; the word is the last field | [`host_and_stub_infos_hold_undefined_and_the_word_is_the_last_field`] |
//! | T-N3 the IC tests in arms 0 and K | `tests::ic::each` (arms 0 and NL1: the IC and accessor IC tests), [`the_fused_named_loads_run_in_arm_k_as_in_arm_l`] (the star-dst named unit) |
//! | T-N4 a vector made while the frame runs is seen by its next named load | [`a_vector_made_in_a_running_frame_is_seen_by_its_next_named_load`] |
//! | T-N7 the facts export is equal in arms L and K | [`the_fused_named_loads_run_in_arm_k_as_in_arm_l`] |
//! | which handlers read the word | [`only_the_one_byte_ring_forms_of_the_nl1_arms_read_the_word`] |
//!
//! The match loop (`Dispatch::Match`) runs the base bodies of the 4 ring opcodes in every arm
//! until its pick (car 3 design 2.1 S-3 place 4, the MEGA-LEAN member) lands, so the read
//! counts are checked in the sibling expansion only.

use core::mem::{offset_of, size_of};

use ep9_bytecode::{FeedbackSlotKind, FunctionBuilder, FunctionId, VerifiedUnit};
use ep9_platform::set_arm::{ARM_0, MEGA_LEAN, NL1};

use super::ic::{Site, T, int, object_prototype, object_with};
use super::{Asm, config, isolate, meta, on_big_stack, print, unit};
use crate::feedback;
use crate::frame::UNDEFINED;
use crate::ic::{self, State};
use crate::interp::BUDGET;
use crate::runtime::val;
use crate::set_arm_init::set_arm_for_test;
use crate::unit::FunctionInfo;
use crate::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, Value};

/// The vector of `fi` (`feedback::vector`), after a check of the NL-1 word: it holds the unit
/// slot value, and UNDEFINED exactly when `fi` has no vector (T-N1). `tests::feedback` reads
/// each vector through this, so every moment those tests check has the word checked too.
pub(super) fn vector_of(fi: &FunctionInfo) -> Option<u64> {
    let v = feedback::vector(fi);
    assert_eq!(
        fi.vector.get(),
        v.unwrap_or(UNDEFINED),
        "the vector word of function {} ({:?})",
        fi.function_id,
        fi.name
    );
    v
}

/// (reads of the word, reads that found a vector) on this thread (`ic::FI_WORD_READS`,
/// `ic::FI_WORD_CELLS`).
fn word_reads() -> (u32, u32) {
    (
        ic::FI_WORD_READS.with(|c| c.get()),
        ic::FI_WORD_CELLS.with(|c| c.get()),
    )
}

/// Whether each function of the last unit of `iso` has a vector, each word checked.
fn vectors(iso: &Isolate) -> Vec<bool> {
    let units = iso.rt.units.borrow();
    let u = units.last().expect("a loaded unit");
    u.infos.iter().map(|fi| vector_of(fi).is_some()).collect()
}

/// T-N1: with a threshold of 2, each function has UNDEFINED in its word until its second
/// call, then the bits of its vector; a collection changes neither (cells do not move). In
/// arms 0 and NL1, every dispatch, with and without GC stress.
#[test]
fn the_word_is_the_unit_slot_value_before_and_after_each_vector() {
    for arm in [ARM_0, NL1] {
        for &d in Dispatch::ALL {
            for stress in [false, true] {
                on_big_stack(move || {
                    set_arm_for_test(arm);
                    let mut c = config(d, stress);
                    c.feedback_threshold = 2;
                    let sites = [Site::Get("x"), Site::Set("x", false), Site::Define("y")];
                    let mut t = T::new(c, &sites);
                    let label = format!("arm {arm:02X} {} stress={stress}", d.name());
                    // The script made its vector at entry; f0, f1, f2 have none yet.
                    assert_eq!(vectors(&t.iso), [true, false, false, false], "{label}");
                    let o = object_with(t.rt(), object_prototype(t.rt()), &[("x", int(1))]);
                    let h = t.keep(o);
                    for i in 0..3 {
                        t.ok(i, o, int(2));
                    }
                    assert_eq!(vectors(&t.iso), [true, false, false, false], "{label}");
                    for i in 0..3 {
                        t.ok(i, o, int(3));
                        let mut want = [true, false, false, false];
                        for w in want.iter_mut().take(i + 2) {
                            *w = true;
                        }
                        assert_eq!(vectors(&t.iso), want, "{label} after f{i}");
                    }
                    t.collect();
                    assert_eq!(vectors(&t.iso), [true; 4], "{label} after a collection");
                    for i in 0..3 {
                        t.ok(i, o, int(4));
                    }
                    assert_eq!(vectors(&t.iso), [true; 4], "{label}");
                    t.release(h);
                });
            }
        }
    }
}

/// T-N2: the host and stub constructors put UNDEFINED in the word (as the bytecode one does,
/// T-N1), and the word is the last field: every `layout::FI_*` offset (the VM_LAYOUT offsets
/// that native code bakes in) lies below it, so none moved.
#[test]
fn host_and_stub_infos_hold_undefined_and_the_word_is_the_last_field() {
    let host = FunctionInfo::host(print, "h", 1, false);
    assert_eq!(host.vector.get(), UNDEFINED);
    assert!(host.feedback.get().is_null());
    let stub = FunctionInfo::stub(core::ptr::null());
    assert_eq!(stub.vector.get(), UNDEFINED);
    assert!(stub.feedback.get().is_null());
    let word = offset_of!(FunctionInfo, vector);
    assert_eq!(word + size_of::<u64>(), size_of::<FunctionInfo>());
    use crate::layout::{
        FI_CODE, FI_FEEDBACK, FI_PARAMETER_COUNT, FI_REGISTER_COUNT, FI_SLOT_ENTRY, FI_SLOT_KIND,
    };
    for (name, off) in [
        ("FI_CODE", FI_CODE),
        ("FI_SLOT_KIND", FI_SLOT_KIND),
        ("FI_SLOT_ENTRY", FI_SLOT_ENTRY),
        ("FI_REGISTER_COUNT", FI_REGISTER_COUNT),
        ("FI_PARAMETER_COUNT", FI_PARAMETER_COUNT),
        ("FI_FEEDBACK", FI_FEEDBACK),
    ] {
        assert!(off < word, "{name} {off} is not below the word {word}");
    }
}

/// The script defines the global `f`: `function f(a) { let s; for (let i = 0; i < n; i++)
/// s = a.x; return s; }` (one-byte GetNamedProperty; slot `Asm::named`).
fn loop_load_unit(n: i32) -> VerifiedUnit {
    let mut f = Asm::new(meta("f", 1, 0, 0, 0));
    let a = f.b.parameter(0);
    let (i, s) = (f.b.new_register(), f.b.new_register());
    let k = f.b.string_constant("x");
    f.b.lda_zero().star(i);
    f.b.lda_undefined().star(s);
    let head = f.b.bound_label();
    let exit = f.b.new_label();
    f.b.lda_smi(n).test_less_than(i, f.cmp).jump_if_false(exit);
    f.b.get_named_property(a, k, f.named).star(s);
    f.b.ldar(i).inc(f.bin).star(i).jump_loop(head, 0, f.loop_);
    f.b.bind(exit);
    f.b.ldar(s).return_();
    let mut sc = Asm::script(0);
    let kf = sc.b.function_constant(FunctionId(1));
    sc.b.create_closure(kf, sc.closure, 0);
    sc.sta_global("f");
    sc.b.lda_undefined().return_();
    unit("", vec![sc.finish(), f.finish()])
}

/// T-N4 (`H14:42`): `f` is called once (below the threshold 8, so it starts with no vector),
/// and its loop has 2 x BUDGET back edges, so a poll in the loop makes its vector
/// (`feedback::ensure`) while the frame runs. The next named loads of that frame see it: the
/// site records its case and is monomorphic after the call, the answer is right, and in the
/// NL1 arms of the sibling expansion the word was read at each load and found the vector at
/// the loads after the poll (a miss that records, then hits).
#[test]
fn a_vector_made_in_a_running_frame_is_seen_by_its_next_named_load() {
    let n = 2 * BUDGET as i32;
    for arm in [ARM_0, NL1, MEGA_LEAN | NL1] {
        for &d in Dispatch::ALL {
            for stress in [false, true] {
                on_big_stack(move || {
                    set_arm_for_test(arm);
                    let c = config(d, stress);
                    assert_eq!(
                        c.feedback_threshold,
                        IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD
                    );
                    let mut iso = isolate(c);
                    iso.with_cx_checkpoint(|cx| {
                        cx.run_script(loop_load_unit(n), "nl1.js").map(|_| ())
                    })
                    .unwrap();
                    let label = format!("arm {arm:02X} {} stress={stress}", d.name());
                    assert_eq!(vectors(&iso), [true, false], "{label}: before the call");
                    let o = object_with(&iso.rt, object_prototype(&iso.rt), &[("x", int(7))]);
                    let h = iso.rt.heap.new_global(val(o));
                    let f = iso.global_raw("f").unwrap();
                    let (r0, c0) = word_reads();
                    let got = iso.call_raw(f, Value::UNDEFINED, &[val(o)]).unwrap();
                    let (r1, c1) = word_reads();
                    assert_eq!(got.to_bits(), int(7), "{label}");
                    assert_eq!(vectors(&iso), [true, true], "{label}: after the call");
                    {
                        let units = iso.rt.units.borrow();
                        let fi = &units.last().unwrap().infos[1];
                        assert_eq!(fi.invocations.get(), 1, "{label}: made at a poll");
                        let v = vector_of(fi).unwrap();
                        let slot = Asm::new(meta("f", 1, 0, 0, 0)).named.index() as u32;
                        assert_eq!(ic::state(v, slot), State::Monomorphic, "{label}");
                    }
                    let (reads, cells) = (r1 - r0, c1 - c0);
                    if arm & NL1 != 0 && d == Dispatch::Sibling {
                        assert_eq!(reads, n as u32, "{label}: one word read per load");
                        assert!(cells >= 2 && cells < reads, "{label}: {cells} of {reads}");
                    } else if d == Dispatch::Sibling {
                        assert_eq!((reads, cells), (0, 0), "{label}: no word read");
                    }
                    iso.rt.heap.drop_global(h);
                });
            }
        }
    }
}

/// The script defines `f(a, b)` (the 4 ring opcodes, one-byte: `a.x` (0x21), `r = a.x`
/// (0x9e), `a.y = b` (0x24), CreateDataPropertyOrThrow(a, "z", b) (0x25), each with its own
/// slot; returns `r`) and `g(a)` (`return a.x` as a `Wide` 0x21: the name constant at index
/// 300).
fn ring_unit() -> VerifiedUnit {
    let mut f = FunctionBuilder::new(meta("f", 2, 0, 0, 0));
    let (a, b) = (f.parameter(0), f.parameter(1));
    let r = f.new_register();
    let s: [_; 4] = [
        f.feedback_slot(FeedbackSlotKind::LoadNamed),
        f.feedback_slot(FeedbackSlotKind::LoadNamed),
        f.feedback_slot(FeedbackSlotKind::StoreNamed),
        f.feedback_slot(FeedbackSlotKind::DefineNamedOwn),
    ];
    let (kx, ky, kz) = (
        f.string_constant("x"),
        f.string_constant("y"),
        f.string_constant("z"),
    );
    f.get_named_property(a, kx, s[0]);
    f.get_named_property_star(a, kx, s[1], r);
    f.ldar(b).set_named_property(a, ky, s[2]);
    f.ldar(b).define_named_own_property(a, kz, s[3]);
    f.ldar(r).return_();
    let mut g = FunctionBuilder::new(meta("g", 1, 0, 0, 0));
    let ga = g.parameter(0);
    let gs = g.feedback_slot(FeedbackSlotKind::LoadNamed);
    for i in 0..300 {
        g.number_constant(f64::from(i) + 0.5);
    }
    let gk = g.string_constant("x");
    assert!(gk.index() >= 256);
    g.get_named_property(ga, gk, gs).return_();
    let mut sc = Asm::script(0);
    for (i, name) in ["f", "g"].into_iter().enumerate() {
        let k = sc.b.function_constant(FunctionId(i as u32 + 1));
        sc.b.create_closure(k, sc.closure, 0);
        sc.sta_global(name);
    }
    sc.b.lda_undefined().return_();
    unit(
        "",
        vec![sc.finish(), f.finish().unwrap(), g.finish().unwrap()],
    )
}

/// The handler sets of the arms (`interp::ops::cx_table`) in the sibling expansion, with the
/// `full` table (feedback FULL) and the `ics_only` table (the jitless default): the 4 one-byte
/// ring opcodes read the word once each in the arms N and MN, and never in the arms 0 and M; a
/// `Wide` 0x21 never reads it (its fast body is the base body in every arm). The answers are
/// the same in each arm.
#[test]
fn only_the_one_byte_ring_forms_of_the_nl1_arms_read_the_word() {
    const CALLS: u32 = 5;
    for exec in [
        ExecOptions::jitless(),
        ExecOptions::jitless().feedback(Feedback::FULL),
    ] {
        for arm in [ARM_0, MEGA_LEAN, NL1, MEGA_LEAN | NL1] {
            on_big_stack(move || {
                set_arm_for_test(arm);
                let mut c = config(Dispatch::Sibling, false);
                c.feedback_threshold = 0;
                let mut iso = Isolate::new_with(c, exec).unwrap();
                iso.with_cx_checkpoint(|cx| cx.run_script(ring_unit(), "ring.js").map(|_| ()))
                    .unwrap();
                let label = format!("arm {arm:02X} {exec:?}");
                let (f, g) = (iso.global_raw("f").unwrap(), iso.global_raw("g").unwrap());
                let p = object_prototype(&iso.rt);
                let o = object_with(&iso.rt, p, &[("x", int(5))]);
                let h = iso.rt.heap.new_global(val(o));
                let per_call = if arm & NL1 != 0 { 4 } else { 0 };
                for k in 0..CALLS {
                    let (r0, c0) = word_reads();
                    let b = int(10 + k as i32);
                    let got = iso.call_raw(f, Value::UNDEFINED, &[val(o), val(b)]);
                    assert_eq!(got.unwrap().to_bits(), int(5), "{label} call {k}");
                    let (r1, c1) = word_reads();
                    assert_eq!((r1 - r0, c1 - c0), (per_call, per_call), "{label} call {k}");
                    assert_eq!(super::ic::own(&iso.rt, o, "y"), Some(b), "{label}");
                    assert_eq!(super::ic::own(&iso.rt, o, "z"), Some(b), "{label}");
                    let (r0, _) = word_reads();
                    let got = iso.call_raw(g, Value::UNDEFINED, &[val(o)]);
                    assert_eq!(got.unwrap().to_bits(), int(5), "{label} wide call {k}");
                    assert_eq!(word_reads().0, r0, "{label}: a Wide 0x21 read the word");
                }
                iso.rt.heap.drop_global(h);
            });
        }
    }
}

/// What [`star_run`] gives: the printed lines, the stub cache hits (`ic::FAST_PROBE_HITS`,
/// `ic::HANDLER_PROBE_HITS`), the exported facts (one line per record, the unit hash written
/// as `UNIT`) and the GC count at the export.
type StarRun = (Vec<String>, [u32; 2], Vec<String>, u64);

/// The fused form of the star-dst named unit (`tests::star_dst::named_unit`: every receiver
/// kind, the hit, miss, getter, proxy and megamorphic paths, one-byte scale) after its
/// receivers (`tests::star_dst::receivers`), in a new isolate of dispatch `d`, feedback `f`,
/// GC stress `stress`, eager feedback, in the arm `arm` (the form of `tests::star_dst`
/// `run_form`, with the arm set on the thread of the isolate).
fn star_run(arm: u8, d: Dispatch, f: Feedback, stress: bool) -> StarRun {
    use super::star_dst::{Form, named_unit, receivers};
    use super::{print, take_output};
    on_big_stack(move || {
        set_arm_for_test(arm);
        let mut c = config(d, stress);
        c.feedback_threshold = 0;
        let mut iso = Isolate::new_with(c, ExecOptions::default().feedback(f)).unwrap();
        iso.register_host_function("print", 1, print);
        take_output();
        ic::FAST_PROBE_HITS.with(|c| c.set(0));
        ic::HANDLER_PROBE_HITS.with(|c| c.set(0));
        iso.with_cx_checkpoint(receivers).unwrap();
        let unit = named_unit(Form::Fused);
        let hash = unit.content_hash();
        let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "star.js").map(|_| ()));
        let mut out = take_output();
        if let Err(e) = r {
            out.push(format!("uncaught {e} {:?}", e.stack));
        }
        let probes = [
            ic::FAST_PROBE_HITS.with(|c| c.get()),
            ic::HANDLER_PROBE_HITS.with(|c| c.get()),
        ];
        let collections = iso.gc_stats().collections;
        let snap = crate::abi::export_facts(&iso, &hash).expect("the unit is loaded");
        let named = format!("{hash:?}");
        let facts = snap
            .records_with_meta()
            .map(|(k, v, m)| format!("{k:?} {v:?} {m:?}").replace(&named, "UNIT"))
            .collect();
        iso.collect_garbage();
        iso.verify_heap().unwrap();
        (out, probes, facts, collections)
    })
}

/// T-N3 and T-N7 on the star-dst named unit (0x21 and the fused 0x9e at every receiver kind):
/// in every dispatch, feedback mode and GC stress mode, arm L (`MEGA_LEAN`) and arm K
/// (`MEGA_LEAN | NL1`) print what arm 0 prints; K probes the stub cache as often as L and, in
/// the runs with no GC before the export, exports the same facts (NL-1 changes no answer, no
/// IC path and no fact; the facts that the tiers read, M-R9).
#[test]
fn the_fused_named_loads_run_in_arm_k_as_in_arm_l() {
    for &d in Dispatch::ALL {
        for f in [Feedback::FULL, Feedback::ICS_ONLY] {
            for stress in [false, true] {
                let label = format!("{} {} stress={stress}", d.name(), f.name());
                let base = star_run(ARM_0, d, f, stress);
                let l = star_run(MEGA_LEAN, d, f, stress);
                let k = star_run(MEGA_LEAN | NL1, d, f, stress);
                assert!(!base.0.is_empty(), "{label}: no output");
                assert_eq!(l.0, base.0, "{label}: arm L differs from arm 0");
                assert_eq!(k.0, base.0, "{label}: arm K differs from arm 0");
                assert_eq!(k.1, l.1, "{label}: stub cache hits, K vs L");
                assert!(!k.2.is_empty(), "{label}: no facts");
                if !stress {
                    assert_eq!([l.3, k.3], [0, 0], "{label}: a GC ran before the export");
                    assert_eq!(k.2, l.2, "{label}: facts, K vs L");
                }
            }
        }
    }
}
