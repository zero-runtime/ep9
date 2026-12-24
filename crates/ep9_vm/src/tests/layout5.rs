//! OBJECT_LAYOUT 5, IC_LAYOUT 3 and VM_LAYOUT 1 (M5-P0, owner P0-VM5; plan v10 §2.3, §2.4): the
//! versions, the kind ids 81-83 (declared; registered by their builders or still free), the
//! elements-kind values, `Atom::Callee`, and the `crate::layout` export read on live objects
//! in the default build (C-18: the export is no longer behind `spike-native`). The probes of
//! three append-only lists (MODES-CHECK-w22): H18 kind value 15, H17 rep value 7 and H29 value
//! repr 7, each the top of its field, never the next free value (README §3.4).

use std::hint::black_box;

use ep9_bytecode::{FunctionId, VerifiedUnit};
use ep9_heap::{CellKind, CellSize, KindError, KindId};

use super::{Asm, config, isolate, meta, unit};
use crate::atoms::Atom;
use crate::elements::{self, Storage, kind as ek};
use crate::frame::{UNDEFINED, int32_bits, int32_of};
use crate::object::{self, arr, delems, realmf};
use crate::{Dispatch, IsolateConfig, kinds, layout, shape, versions};

fn dummy_trace(_: ep9_heap::CellPtr, _: &mut ep9_heap::Tracer<'_>) {}

fn dummy_kind(name: &'static str) -> CellKind {
    CellKind {
        name,
        size: CellSize::Fixed(16),
        trace: dummy_trace,
    }
}

// ---- versions -------------------------------------------------------------------------------

/// The month-5 versions (V10-D2): OBJECT_LAYOUT 4 -> 5, IC_LAYOUT 2 -> 3 and the new VM_LAYOUT 1
/// move once in M5-P0; FRAME 2, DEOPT_META 0 (V10-D29), the builtin ABI 1 and the bytecode ABI
/// 5 stay.
#[test]
fn month_5_versions() {
    // OBJECT_LAYOUT 6, IC_LAYOUT 4 (M6-P0) and VM_LAYOUT 2 (T1 S4a) keep every month-5 kind, id
    // and field checked here; `tests::layout6` pins the version numbers.
    assert!(black_box(versions::OBJECT_LAYOUT_VERSION) >= 5);
    assert!(black_box(versions::IC_LAYOUT_VERSION) >= 3);
    assert_eq!(versions::VM_LAYOUT_VERSION, 2);
    assert_eq!(
        (
            versions::FRAME_VERSION,
            versions::BUILTIN_ABI_VERSION,
            versions::DEOPT_META_VERSION,
            ep9_bytecode::ABI_VERSION
        ),
        (2, 1, 1, 7)
    );
}

// ---- kinds ----------------------------------------------------------------------------------

#[test]
fn the_month_5_kind_ids() {
    assert_eq!(
        [kinds::ELEMENTS_DOUBLE, kinds::ELEMENTS_DICT, kinds::FUSE].map(KindId::get),
        [81, 82, 83]
    );
    assert_eq!(
        (
            layout::KIND_ELEMENTS,
            layout::KIND_ELEMENTS_DOUBLE,
            layout::KIND_ELEMENTS_DICT
        ),
        (65, 81, 82)
    );
}

/// M5-P0 registers none of 81-83 (their builders do: ELEM1, ELEM2, FR0 if a fuse needs a
/// cell). On a new isolate each is free, or taken by its builder; never another error.
#[test]
fn the_month_5_kinds_are_reserved_or_registered() {
    for id in [kinds::ELEMENTS_DOUBLE, kinds::ELEMENTS_DICT, kinds::FUSE] {
        let iso = isolate(config(Dispatch::DEFAULT, false));
        match iso.rt.heap.register_kind(id, dummy_kind("test")) {
            Ok(()) | Err(KindError::Taken(_)) => {}
            Err(e) => panic!("kind {}: {e:?}", id.get()),
        }
    }
}

/// The elements-kind values, their storage forms and the IC_LAYOUT 3 kinds-set bits
/// (V10-A21, MC-w15-21).
#[test]
fn elements_kind_values_and_storage_forms() {
    assert_eq!(
        [
            ek::PACKED_INT32,
            ek::HOLEY_INT32,
            ek::PACKED_DOUBLE,
            ek::HOLEY_DOUBLE,
            ek::PACKED_ELEMENTS,
            ek::HOLEY_ELEMENTS,
            ek::DICTIONARY
        ],
        [0, 1, 2, 3, 4, 5, 6]
    );
    // Only the values as built (0-6): an append at 7 keeps this test (H18 append-only part);
    // `h18_kind_value_probe_15` checks that an unknown value is refused.
    let forms: Vec<_> = (0..7).map(elements::storage).collect();
    use Storage::{Dictionary, Doubles, Values};
    assert_eq!(
        forms,
        [
            Some(Values),
            Some(Values),
            Some(Doubles),
            Some(Doubles),
            Some(Values),
            Some(Values),
            Some(Dictionary)
        ]
    );
    let holey: Vec<u8> = (0..7).filter(|&k| elements::is_holey(k)).collect();
    assert_eq!(holey, [1, 3, 5]);
    // One bit per value 0-6 from bit 10; bits 0-9 keep their IC_LAYOUT 2 meaning.
    for k in 0..7u8 {
        let bit = elements::kinds_set_bit(k);
        assert_eq!(bit, 1 << (10 + u32::from(k)), "kind {k}");
        assert_ne!(bit & elements::KINDS_SET_MASK, 0, "kind {k}");
        assert_eq!(
            bit & (crate::profile::keyed::HOLE | crate::profile::keyed::OUT_OF_BOUNDS),
            0
        );
    }
    // The shape bits: counts 28-31, free of the kind id (20-27).
    assert_eq!(shape::ELEMENTS_KIND_SHIFT, 28);
    assert_eq!(
        (ek::MAX as u32) << shape::ELEMENTS_KIND_SHIFT,
        shape::ELEMENTS_KIND_MASK as u32
    );
    assert_eq!(layout::SHAPE_ELEMENTS_KIND_SHIFT, 28);
    assert_eq!(layout::KEYED_KINDS_SET_SHIFT, 10);
    // A value that is not a JS object reads as HOLEY_ELEMENTS (the most general dense kind).
    assert_eq!(elements::kind_of_array(UNDEFINED), ek::HOLEY_ELEMENTS);
}

/// H18 "elements kind values (append-only)": kind 15, the top of the 4 shape bits (never the
/// next free value 9), is refused today (MODES-CHECK-w22 MC-w22-1). It has no storage form and
/// no FactSnapshot kind, and an object whose shape holds it fails the storage-form check
/// (`elements::storage_form_ok`, `elements::check`). Its kinds-set bit (25) is inside the
/// IC_LAYOUT 4 mask (bits 10-25, V11-D4), so its append will move no IC_LAYOUT (it was outside
/// the IC_LAYOUT 3 mask, bits 10-16).
#[test]
fn h18_kind_value_probe_15() {
    const PROBE: u8 = 15;
    assert_eq!(PROBE, ek::MAX, "15 is the top of the 4 shape bits");
    assert_eq!(elements::storage(PROBE), None);
    assert_eq!(elements::to_fact(PROBE), None);
    assert_eq!(elements::kinds_set_bit(PROBE), 1 << 25);
    assert_ne!(elements::kinds_set_bit(PROBE) & elements::KINDS_SET_MASK, 0);
    let iso = isolate(config(Dispatch::DEFAULT, false));
    let rt = &*iso.rt;
    let a = object::new_array(rt, 1);
    assert!(object::array_set(rt, a, 0, int32_bits(1)));
    let s = shape::shape_of(a);
    assert!(elements::storage_form_ok(a));
    let t = shape::with_elements_kind(rt, s, PROBE).expect("a shape of kind 15");
    assert_eq!(shape::elements_kind(t), PROBE);
    shape::install(rt, a, t);
    assert!(!elements::storage_form_ok(a), "kind 15 has no storage form");
    assert!(elements::check(a).is_err());
    shape::install(rt, a, s);
    elements::check(a).unwrap();
}

/// The ELEMENTS_DOUBLE layout and its hole (V9-D39): a NaN that is not the canonical NaN, so
/// no DOUBLE store writes it.
#[test]
fn the_double_elements_layout() {
    assert_eq!((delems::CAPACITY, delems::DATA), (8, 16));
    assert_eq!(delems::HOLE, 0xFFF7_FFFF_FFF7_FFFF);
    assert!(f64::from_bits(delems::HOLE).is_nan());
    assert_eq!(delems::CANONICAL_NAN, f64::NAN.to_bits());
    assert_ne!(delems::HOLE, delems::CANONICAL_NAN);
    assert_eq!(
        (
            layout::ELEMENTS_DOUBLE_CAPACITY,
            layout::ELEMENTS_DOUBLE_DATA,
            layout::ELEMENTS_DOUBLE_HOLE
        ),
        (8, 16, delems::HOLE)
    );
}

/// The shape bit positions of OBJECT_LAYOUT 5: the slack counter in a root shape's flags bits
/// 4-7, the representation in details bits 4-6 and the const bit 7.
#[test]
fn the_shape_bit_positions() {
    assert_eq!(shape::flag::SLACK_MASK, 0xF0);
    let used = shape::flag::EXTENSIBLE
        | shape::flag::DICTIONARY
        | shape::flag::PROTOTYPE
        | shape::flag::UNIQUE;
    assert_eq!(used & shape::flag::SLACK_MASK, 0);
    assert_eq!((shape::rep::MASK, shape::DETAILS_CONST), (0x70, 0x80));
    assert_eq!(
        [
            shape::rep::NONE,
            shape::rep::INT32,
            shape::rep::DOUBLE,
            shape::rep::HEAP,
            shape::rep::ANY
        ],
        [0, 1, 2, 3, 4]
    );
}

/// H17 "representation values (append-only)": rep 7, the top of the 3-bit field (never the
/// next free value 5), is refused today (MODES-CHECK-w22 MC-w22-2). Only debug asserts refuse
/// it (`Details::with_field_bits`, `Details::from_bits`: the "not yet used" checks, which an
/// append changes in its fill). In every build a field of rep 7 takes no value without a
/// widening (`field_rep::fits`) and a store IC gets no checked handler for it (`smi::checked`).
#[test]
fn h17_rep_value_probe_7() {
    use crate::field_rep;
    use crate::ic::smi;
    const PROBE: i32 = 7;
    assert_eq!(
        shape::rep::MASK >> shape::rep::SHIFT,
        PROBE,
        "7 is the top of the field"
    );
    for v in [
        int32_bits(1),
        ep9_value::Value::double(0.5).to_bits(),
        UNDEFINED,
    ] {
        assert!(field_rep::fits(shape::rep::ANY, v));
        assert!(!field_rep::fits(PROBE, v), "rep 7 holds no value");
    }
    assert!(smi::checked(smi::FIELD_IN_OBJECT, shape::rep::ANY).is_some());
    assert_eq!(smi::checked(smi::FIELD_IN_OBJECT, PROBE), None);
    let d = shape::Details::new(0, 0);
    assert_eq!(d.with_field_bits(shape::ANY_FIELD).rep(), shape::rep::ANY);
    if cfg!(debug_assertions) {
        let r = std::panic::catch_unwind(|| d.with_field_bits(PROBE << shape::rep::SHIFT));
        assert!(r.is_err(), "the debug assert refuses rep 7");
    }
}

/// `Atom::Callee` is a predefined atom (V10-D11), appended after the week-4 list (id 35).
#[test]
fn callee_is_a_predefined_atom() {
    assert_eq!((Atom::Callee.id(), Atom::Callee.text()), (35, "callee"));
    assert_eq!(Atom::ALL[35], Atom::Callee);
    let iso = isolate(config(Dispatch::DEFAULT, false));
    let rt = &*iso.rt;
    rt.heap.collect();
    assert_eq!(
        crate::atoms::intern_str(rt, "callee"),
        rt.atom(Atom::Callee)
    );
}

/// H29 "value repr (append-only)": value-tag bits 4-6 hold 0 Tagged, 1 Int32, 2 Bool and
/// 3 Float64. Repr 7, the top of the 3-bit field (never the next free value 4), is refused by
/// the deopt reader (`deopt::Table::decode`, "4-7 refused"), so `CodeMeta::read` refuses the
/// code object and it is not installed (MODES-CHECK-w22 MC-w22-19).
#[test]
fn h29_value_repr_probe_7() {
    use crate::deopt::{CodeMeta, Table, form};
    const PROBE: u8 = 7;
    assert_eq!(
        form::REPR_MASK >> form::REPR_SHIFT,
        PROBE,
        "7 is the top of the field"
    );
    // One exit record (pc 8, bytecode 0, counter 0, no feedback slot, reason 0, no inline
    // frame) with one value: machine register 0 into the accumulator, in the repr `repr`.
    let table = |repr: u8| -> Vec<u8> {
        let tag = form::LOC_REG | repr << form::REPR_SHIFT | form::ACC;
        vec![1, 0, form::RECORD_EXIT, 8, 0, 0, 0, 0, 0, 1, tag, 0]
    };
    // The wire values as built, and the Repr each decodes to (Spike C `deopt_meta.rs` writes
    // the same values): a swap or a reuse of a value fails here.
    use crate::deopt::Repr;
    let built = [Repr::Tagged, Repr::Int32, Repr::Bool, Repr::Float64];
    for (repr, want) in (0u8..).zip(built) {
        let t = Table::decode(&table(repr)).unwrap_or_else(|e| panic!("repr {repr}: {e}"));
        assert_eq!(t.records[0].values[0].repr, want, "repr {repr}");
        assert!(CodeMeta::read(16, 0, &table(repr), |_| true).is_ok());
    }
    let e = Table::decode(&table(PROBE)).unwrap_err();
    assert!(e.contains("unknown repr 7"), "{e}");
    let e = CodeMeta::read(16, 0, &table(PROBE), |_| true)
        .err()
        .expect("the code object is refused");
    assert!(e.contains("unknown repr 7"), "{e}");
}

// ---- layout facts on live objects --------------------------------------------------------------

/// The `Cx` offsets (VM_LAYOUT 1) read the live `Cx` of a default-build isolate: the three native
/// fields exist in every build; `runtime_table` is set in every build (M7-P3, MC-w30-8).
#[test]
fn the_cx_offsets_read_the_live_cx() {
    let iso = isolate(IsolateConfig::default());
    let base = core::ptr::from_ref::<crate::interp::Cx>(&iso.cx).cast::<u8>();
    // SAFETY: each offset names a word-sized field of the live `Cx`.
    unsafe {
        let word = |off: usize| base.add(off).cast::<usize>().read();
        assert_eq!(layout::CX_TABLE, 0);
        assert_eq!(word(layout::CX_TABLE), iso.cx.table[0] as usize);
        assert_eq!(word(layout::CX_STACK_LIMIT), iso.cx.stack_limit.addr());
        assert_eq!(
            base.add(layout::CX_BUDGET).cast::<i64>().read(),
            iso.cx.budget
        );
        assert_eq!(word(layout::CX_GLOBAL_THIS) as u64, iso.rt.global());
        assert_eq!(word(layout::CX_INTERRUPT), iso.cx.interrupt.addr());
        assert_eq!(word(layout::CX_NATIVE_LIMIT), iso.rt.native_limit);
        assert_ne!(word(layout::CX_NATIVE_LIMIT), 0);
        assert_eq!(
            word(layout::CX_RUNTIME_TABLE),
            core::ptr::from_ref(&crate::native::RUNTIME_TABLE).addr()
        );
        assert_eq!(word(layout::CX_UNIT_DATA), 0);
        assert_eq!(word(layout::CX_OUT_FP), iso.cx.out_fp.addr());
        assert_eq!(word(layout::CX_OUT_PC), iso.cx.out_pc.addr());
    }
}

/// The RuntimeTable (VM_LAYOUT 1): one pointer per entry, in declaration order. The entries
/// are append-only (H13-Q3, M5-P0-ORCH-9): the test checks the prefix of entries 0-10 at 8 *
/// index and a length of at least 11, so an append fails no test and moves no version.
#[test]
fn the_runtime_table_offsets() {
    let rt = [
        layout::RT_POLL,
        layout::RT_CALL_ANY,
        layout::RT_ADD,
        layout::RT_INC,
        layout::RT_COMPARE,
        layout::RT_STACK_OVERFLOW,
        layout::RT_THROW,
        layout::RT_UNWIND,
        layout::RT_GET_KEYED,
        layout::RT_SET_KEYED,
        // Appended by M5-P0 (V10-D39): the deopt entry, entry 10.
        layout::RT_DEOPT,
    ];
    for (i, off) in rt.into_iter().enumerate() {
        assert_eq!(off, i * 8);
    }
    assert!(size_of::<layout::RuntimeTable>() >= rt.len() * 8);
    assert_eq!(rt.len(), 11, "the prefix this test checks");
}

/// The VM_LAYOUT 1 numbers native code reads, pinned (M5-P0 review F2): the live-object tests
/// above follow a moved field, so only this test fails when a `Cx` or `FunctionInfo` field
/// moves. 64-bit targets; every feature set has the same numbers (C-18: no `Cx` field is
/// gated since M5-P0).
#[cfg(target_pointer_width = "64")]
#[test]
fn vm_layout_1_offsets_are_pinned() {
    const MOVED: &str = "a changed number moves VM_LAYOUT_VERSION (or OBJECT_LAYOUT for CONTEXT_*)";
    let cx = [
        layout::CX_TABLE,
        layout::CX_STACK_LIMIT,
        layout::CX_BUDGET,
        layout::CX_GLOBAL_THIS,
        layout::CX_OUT_FP,
        layout::CX_OUT_PC,
        layout::CX_INTERRUPT,
        layout::CX_NATIVE_LIMIT,
        layout::CX_RUNTIME_TABLE,
        layout::CX_UNIT_DATA,
    ];
    assert_eq!(
        cx,
        [0, 2056, 2064, 2072, 2080, 2088, 2104, 2112, 2120, 2136],
        "{MOVED}"
    );
    let fi = [
        layout::FI_SLOT_KIND,
        layout::FI_SLOT_ENTRY,
        layout::FI_REGISTER_COUNT,
        layout::FI_PARAMETER_COUNT,
        layout::FI_CODE,
        layout::FI_FEEDBACK,
    ];
    assert_eq!(fi, [0, 8, 16, 20, 32, 104], "{MOVED}");
    let context = [
        layout::CONTEXT_PREVIOUS,
        layout::CONTEXT_SCOPE,
        layout::CONTEXT_LENGTH,
        layout::CONTEXT_SLOTS,
    ];
    assert_eq!(context, [8, 16, 24, 32], "{MOVED}");
    // VM_LAYOUT 2 (T1 S4a) appended its offsets after these (`tests::tier`); none of these moved.
    assert_eq!(versions::VM_LAYOUT_VERSION, 2, "{MOVED}");
}

/// Arrays (ARRAY +32 allocation site, OBJECT_LAYOUT 5) and REALM (+48, +56) on live cells; the
/// ELEMENTS cell of an array has kind `KIND_ELEMENTS`.
#[test]
fn arrays_and_realms_on_live_cells() {
    let iso = isolate(config(Dispatch::DEFAULT, false));
    let rt = &*iso.rt;
    let a = object::new_array(rt, 2);
    object::array_set(rt, a, 0, int32_bits(5));
    // SAFETY: `a`, its ELEMENTS cell and the realm are live cells of `iso`, which runs
    // nothing while this reads.
    unsafe {
        let kind = |c: u64| ((c as usize + layout::KIND_BYTE as usize) as *const u8).read();
        assert_eq!(kind(a), layout::KIND_ARRAY);
        assert_eq!(word_at(a, arr::ALLOC_SITE), UNDEFINED);
        assert_eq!(arr::ALLOC_SITE, arr::LENGTH + 8);
        assert_eq!(int32_of(word_at(a, layout::ARRAY_LENGTH as usize)), 1);
        let e = word_at(a, layout::ARRAY_ELEMENTS as usize);
        assert_eq!(kind(e), layout::KIND_ELEMENTS);
        assert_eq!(word_at(e, layout::ELEMENTS_DATA as usize), int32_bits(5));
        let realm = rt.root(crate::runtime::Root::Realm);
        assert_eq!(kind(realm), kinds::REALM.get());
        assert_eq!(
            (
                realmf::MAPPED_ARGUMENTS_SHAPE,
                realmf::UNMAPPED_ARGUMENTS_SHAPE,
                realmf::SIZE
            ),
            (48, 56, 64)
        );
        assert_eq!(word_at(realm, realmf::MAPPED_ARGUMENTS_SHAPE), UNDEFINED);
        assert_eq!(word_at(realm, realmf::UNMAPPED_ARGUMENTS_SHAPE), UNDEFINED);
    }
    // The array cell is 8 B bigger (2 fixed fields); the realm is 7 Values.
    assert_eq!(object::fixed_count(kinds::ARRAY.get()), 2);
}

/// A live CONTEXT cell read through the CONTEXT offsets (MC-w16-16).
#[test]
fn the_context_offsets_read_a_live_context() {
    let iso = isolate(config(Dispatch::DEFAULT, false));
    let rt = &*iso.rt;
    let outer = object::new_context(rt, UNDEFINED, core::ptr::null(), 1);
    let inner = object::new_context(rt, outer, core::ptr::null(), 3);
    object::context_set(rt, inner, 2, int32_bits(9));
    // SAFETY: `outer` and `inner` are live CONTEXT cells; nothing runs.
    unsafe {
        assert_eq!(word_at(inner, layout::CONTEXT_PREVIOUS as usize), outer);
        assert_eq!(
            word_at(inner, layout::CONTEXT_SCOPE as usize),
            crate::frame::native_of(core::ptr::null::<u8>())
        );
        assert_eq!(int32_of(word_at(inner, layout::CONTEXT_LENGTH as usize)), 3);
        assert_eq!(
            word_at(inner, layout::CONTEXT_SLOTS as usize + 8 * 2),
            int32_bits(9)
        );
    }
}

/// `ld2(o)` = `o.b`, run with two receiver shapes: its LoadNamed slot holds a POLY_IC cell, and
/// `POLY_HANDLER` (MC-w16-4) reads each case's handler.
fn poly_program() -> VerifiedUnit {
    let mut ld = Asm::new(meta("ld2", 1, 0, 0, 0));
    let a0 = ld.b.parameter(0);
    ld.get_named(a0, "b");
    ld.b.return_();
    let mut s = Asm::script(0);
    let k = s.b.function_constant(FunctionId(1));
    s.b.create_closure(k, s.closure, 0);
    s.sta_global("ld2");
    let (o1, o2) = (s.b.new_register(), s.b.new_register());
    s.b.create_empty_object_literal().star(o1);
    s.b.lda_smi(7);
    s.set_named(o1, "a");
    s.b.lda_smi(8);
    s.set_named(o1, "b");
    s.b.ldar(o1);
    s.sta_global("o1");
    s.b.create_empty_object_literal().star(o2);
    s.b.lda_smi(1);
    s.set_named(o2, "b");
    s.b.ldar(o2);
    s.sta_global("o2");
    let f = s.f;
    for arg in [o1, o2] {
        s.lda_global("ld2");
        s.b.star(f).call_undefined_receiver1(f, arg, s.call);
    }
    s.b.lda_undefined().return_();
    let script = s.finish();
    unit("", vec![script, ld.finish()])
}

#[test]
fn poly_handler_reads_a_live_poly_ic() {
    let mut iso = isolate(IsolateConfig {
        feedback_threshold: 0,
        ..IsolateConfig::default()
    });
    iso.with_cx_checkpoint(|cx| cx.run_script(poly_program(), "poly.js").map(|_| ()))
        .unwrap();
    let g = |n: &str| iso.global_raw(n).unwrap().to_bits();
    let (o1, o2) = (g("o1"), g("o2"));
    let fi = object::function_info(g("ld2"));
    let v = crate::feedback::vector(fi).expect("a vector");
    let named = Asm::new(meta("x", 0, 0, 0, 0)).named.index();
    let smi =
        |off: u32| int32_bits(layout::SMI_FIELD_IN_OBJECT | (off << layout::SMI_SHIFT) as i32);
    // SAFETY: `v` and the POLY_IC cell are live cells of `iso`, which runs nothing.
    unsafe {
        let at = layout::FEEDBACK_SLOTS as usize + layout::FEEDBACK_SLOT_SIZE as usize * named;
        assert_eq!(word_at(v, at + layout::FEEDBACK_KEY as usize), layout::HOLE);
        let p = word_at(v, at + layout::FEEDBACK_VALUE as usize);
        assert_eq!(
            ((p as usize + layout::KIND_BYTE as usize) as *const u8).read(),
            kinds::POLY_IC.get()
        );
        let shape_id =
            |c: u64| ((c as usize + layout::SHAPE_ID_BYTE as usize) as *const u32).read();
        let case = |i: u32| {
            let at = (layout::POLY_CASES + layout::POLY_CASE_SIZE * i) as usize;
            (
                word_at(p, at) as u32,
                word_at(p, at + layout::POLY_HANDLER as usize),
            )
        };
        assert_eq!(layout::POLY_HANDLER, 8);
        assert_eq!(
            [case(0), case(1)],
            [
                (shape_id(o1), smi(layout::OBJECT_FIELDS + 8)),
                (shape_id(o2), smi(layout::OBJECT_FIELDS)),
            ]
        );
    }
}

/// `ldp(o)` = `o.b`, where `b` is a field of the prototype of `o`: its LoadNamed slot holds an
/// IC_HANDLER cell, which the `IC_HANDLER_*` and `VALIDITY_*` exports read (T1 S6).
fn proto_program() -> VerifiedUnit {
    let mut ld = Asm::new(meta("ldp", 1, 0, 0, 0));
    let a0 = ld.b.parameter(0);
    ld.get_named(a0, "b");
    ld.b.return_();
    let mut s = Asm::script(0);
    let k = s.b.function_constant(FunctionId(1));
    s.b.create_closure(k, s.closure, 0);
    s.sta_global("ldp");
    let f = s.f;
    s.lda_global("o");
    let o = s.b.new_register();
    s.b.star(o);
    for _ in 0..2 {
        s.lda_global("ldp");
        s.b.star(f).call_undefined_receiver1(f, o, s.call);
    }
    s.b.return_();
    let script = s.finish();
    unit("", vec![script, ld.finish()])
}

#[test]
fn the_ic_handler_exports_read_a_live_prototype_load() {
    let mut iso = isolate(IsolateConfig {
        feedback_threshold: 0,
        ..IsolateConfig::default()
    });
    iso.with_cx_checkpoint(|cx| {
        let p = cx.new_object();
        for (key, v) in [("a", 7), ("b", 8)] {
            cx.set(p, key, crate::Local::int32(v), true)?;
        }
        let o = cx.new_object_with_proto(p);
        let g = cx.global();
        cx.set(g, "p", p, true)?;
        cx.set(g, "o", o, true)?;
        let r = cx.run_script(proto_program(), "proto.js")?;
        assert_eq!(r.bits(), int32_bits(8));
        Ok(())
    })
    .unwrap();
    let g = |n: &str| iso.global_raw(n).unwrap().to_bits();
    let (p, o) = (g("p"), g("o"));
    let v = crate::feedback::vector(object::function_info(g("ldp"))).expect("a vector");
    let named = Asm::new(meta("x", 0, 0, 0, 0)).named.index();
    // SAFETY: `v`, the handler and its validity cell are live cells of `iso`, which runs nothing.
    let (h, vc) = unsafe {
        let at = layout::FEEDBACK_SLOTS as usize + layout::FEEDBACK_SLOT_SIZE as usize * named;
        let shape_id = ((o as usize + layout::SHAPE_ID_BYTE as usize) as *const u32).read();
        assert_eq!(
            word_at(v, at + layout::FEEDBACK_KEY as usize) as u32,
            shape_id
        );
        let h = word_at(v, at + layout::FEEDBACK_VALUE as usize);
        let kind_of = |c: u64| ((c as usize + layout::KIND_BYTE as usize) as *const u8).read();
        assert_eq!(kind_of(h), kinds::IC_HANDLER.get());
        assert_eq!(
            int32_of(word_at(h, layout::IC_HANDLER_KIND as usize)),
            layout::IC_HANDLER_PROTO_LOAD
        );
        assert_eq!(word_at(h, layout::IC_HANDLER_REF as usize), p);
        assert_eq!(
            word_at(h, layout::IC_HANDLER_LOCATION as usize),
            int32_bits(
                layout::SMI_FIELD_IN_OBJECT
                    | ((layout::OBJECT_FIELDS + 8) << layout::SMI_SHIFT) as i32
            )
        );
        let vc = word_at(h, layout::IC_HANDLER_CELL as usize);
        assert_eq!(kind_of(vc), kinds::VALIDITY_CELL.get());
        assert_eq!(
            word_at(vc, layout::VALIDITY_STATE as usize),
            layout::VALIDITY_VALID
        );
        (h, vc)
    };
    // A delete on the prototype changes its shape: the state word is not VALID any more.
    iso.with_cx(|cx| {
        let g = cx.global();
        let p = cx.get(g, "p")?.as_object().expect("an object");
        cx.delete(p, "b")
    })
    .unwrap();
    // SAFETY: as above (`h` keeps `vc` live, and the vector keeps `h`; nothing ran on the slot).
    unsafe {
        assert_eq!(word_at(h, layout::IC_HANDLER_CELL as usize), vc);
        assert_ne!(
            word_at(vc, layout::VALIDITY_STATE as usize),
            layout::VALIDITY_VALID
        );
    }
}

/// The word at `addr + off`.
///
/// # Safety
/// `addr + off` is an 8-aligned word of a live cell, and the isolate runs nothing.
unsafe fn word_at(addr: u64, off: usize) -> u64 {
    // SAFETY: the caller's contract.
    unsafe { ((addr as usize + off) as *const u64).read() }
}

/// IC_LAYOUT 3: the ALLOC_SITE handler kind is new and distinct; the IC_HANDLER cell stays 40 B.
#[test]
fn the_alloc_site_handler_kind() {
    use crate::ic::hk;
    let kinds = [
        hk::PROTO_LOAD,
        hk::MISSING,
        hk::ADD,
        hk::GLOBAL,
        hk::CONSTRUCT_SITE,
        hk::INSTANCEOF,
        hk::CLONE,
        hk::ALLOC_SITE,
    ];
    assert_eq!(kinds, [1, 2, 3, 4, 5, 6, 7, 8]);
}

/// The exports of the T1 S6 head 2 inline paths against the VM's own functions
/// (`PROFILE_WINDOW_FLOOR`: `t1_lean_a_keyed_hit_records_above_the_window_floor`).
#[test]
fn the_head_2_exports_are_the_vm_facts() {
    use crate::profile::{compare_bits, int32_pair_bits, nullish_pair_bits, unary_bits};
    let half = crate::Value::number(0.5).to_bits();
    let (null, int) = (crate::Value::NULL.to_bits(), int32_bits(3));
    assert_eq!(layout::BINARY_HINT_NUMBER, unary_bits(half));
    assert_ne!(
        layout::BINARY_HINT_NUMBER,
        int32_pair_bits(crate::conv::BinOp::Mul, half)
    );
    assert_eq!(layout::COMPARE_HINT_NUMBER, compare_bits(half, int));
    assert_eq!(layout::COMPARE_HINT_NUMBER, compare_bits(half, half));
    assert_eq!(
        Some(layout::COMPARE_HINT_NULLISH),
        nullish_pair_bits(null, UNDEFINED)
    );
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let o = iso
        .with_cx(|cx| {
            let o = cx.new_object();
            let g = cx.global();
            cx.set(g, "o", o, true)
        })
        .map(|_| iso.global_raw("o").unwrap().to_bits())
        .unwrap();
    assert_eq!(
        Some(layout::COMPARE_HINT_NULLISH | layout::COMPARE_HINT_RECEIVER),
        nullish_pair_bits(o, null)
    );
    assert_eq!(layout::IC_HANDLER_GLOBAL, crate::ic::hk::GLOBAL);
    // SAFETY: the realm is a live cell of `iso`, which runs nothing.
    unsafe {
        let cx = core::ptr::from_ref(&*iso.cx).cast::<u8>();
        let realm = cx.add(layout::CX_REALM).cast::<u64>().read();
        assert_eq!(realm, iso.cx.realm);
        assert_eq!(
            word_at(realm, layout::REALM_GLOBAL_LEXICAL as usize),
            object::record_get(realm, realmf::GLOBAL_LEXICAL)
        );
    }
}

/// The exports of the T1 S6 head 3b paths: the fit rule that native code makes from the 3
/// checked kinds is `field_rep::handler_fits` for each kind and each class of Value; the header
/// byte and the string facts on live cells.
#[test]
fn the_head_3b_exports_are_the_vm_facts() {
    use crate::{field_rep::handler_fits, ic::smi, string};
    let (number, undefined) = (|n: f64| crate::Value::number(n).to_bits(), UNDEFINED);
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let (text, object) = iso
        .with_cx(|cx| {
            let g = cx.global();
            let s = cx.new_string("four")?;
            cx.set(g, "s", s, true)?;
            let o = cx.new_object();
            cx.set(g, "o", o, true)
        })
        .map(|_| ["s", "o"].map(|n| iso.global_raw(n).unwrap().to_bits()))
        .map(|[s, o]| (s, o))
        .unwrap();
    let ints = [0, 1, -1, i32::MIN, i32::MAX].map(int32_bits);
    let doubles = [0.5, -0.0, f64::NAN, f64::INFINITY, -1e300, 5e-324].map(number);
    let null = crate::Value::NULL.to_bits();
    let others = [text, object, undefined, null, crate::Value::TRUE.to_bits()];
    let plain = [layout::SMI_FIELD_IN_OBJECT, layout::SMI_FIELD_OUT_OF_LINE];
    let checked = [
        layout::SMI_FIELD_INT32_IN_OBJECT,
        layout::SMI_FIELD_NUMBER_IN_OBJECT,
        layout::SMI_FIELD_HEAP_IN_OBJECT,
    ];
    let holds = |kind: i32, sets: &[usize]| {
        plain.contains(&kind)
            || sets
                .iter()
                .any(|&i| kind == checked[i] || kind == checked[i] + 1)
    };
    for kind in 0..=layout::SMI_KIND_MASK {
        for off in [8, 24, layout::SLOTS_DATA as i32, 4096] {
            let h = kind | off << layout::SMI_SHIFT;
            for (values, sets) in [(&ints[..], &[0, 1][..]), (&doubles, &[1]), (&others, &[2])] {
                for &v in values {
                    assert_eq!(holds(kind, sets), handler_fits(h, v), "kind {kind} {v:#x}");
                }
            }
        }
    }
    assert_eq!(layout::SMI_STRING_LENGTH, smi::STRING_LENGTH);
    assert_eq!(layout::KIND_STRING_LAST + 1, kinds::SYMBOL.get());
    assert_eq!(string::str_len(text), 4);
    // SAFETY: the 2 cells are live (globals of `iso`), and `iso` runs nothing.
    unsafe {
        let length = word_at(text, layout::STRING_CELL_LENGTH as usize) as u32;
        assert_eq!(length, 4);
        let state = (object as usize + layout::GC_STATE_BYTE as usize) as *const u8;
        assert_eq!(state.read(), object::cell(object).header().gc_state());
    }
}

/// The generator layout facts for inline `SwitchOnGeneratorState` on a live GENERATOR cell.
#[test]
fn the_generator_exports_read_a_live_generator() {
    let iso = isolate(config(Dispatch::DEFAULT, false));
    let rt = &*iso.rt;
    let g = object::new_generator(
        rt,
        crate::frame::NULL,
        UNDEFINED,
        UNDEFINED,
        UNDEFINED,
        object::genf::MODE_ASYNC_FUNCTION,
        1,
    );
    assert_eq!(layout::KIND_GENERATOR, kinds::GENERATOR.get());
    assert_eq!(layout::GEN_STATE, object::genf::STATE as u32);
    assert_eq!(layout::GEN_STATE_EXECUTING, object::genf::STATE_EXECUTING);
    assert_eq!(layout::GEN_STATE_EXECUTING, -2);
    // SAFETY: `g` is a live GENERATOR cell of `iso`, which runs nothing.
    unsafe {
        let kind = ((g as usize + layout::KIND_BYTE as usize) as *const u8).read();
        assert_eq!(kind, layout::KIND_GENERATOR);
        assert_eq!(
            word_at(g, layout::GEN_STATE as usize),
            int32_bits(layout::GEN_STATE_EXECUTING)
        );
    }
    // The other fields that the generator steps of T1 text read and write.
    let regs = object::new_list(rt, 2, UNDEFINED);
    object::gen_set(rt, g, object::genf::FUNCTION, crate::frame::NULL);
    object::gen_set(rt, g, object::genf::REGS, regs);
    object::gen_set(rt, g, object::genf::ASYNC, regs);
    object::gen_set(rt, g, object::genf::RESUME_MODE, int32_bits(2));
    // SAFETY: as above.
    unsafe {
        assert_eq!(
            word_at(g, layout::GEN_MODE as usize),
            int32_bits(layout::GEN_MODE_ASYNC_FUNCTION)
        );
        assert_eq!(
            word_at(g, layout::GEN_FUNCTION as usize),
            crate::frame::NULL
        );
        assert_eq!(word_at(g, layout::GEN_CONTEXT as usize), UNDEFINED);
        assert_eq!(word_at(g, layout::GEN_REGS as usize), regs);
        assert_eq!(word_at(g, layout::GEN_ASYNC as usize), regs);
        assert_eq!(int32_of(word_at(g, layout::GEN_RESUME_MODE as usize)), 2);
    }
    object::gen_set(rt, g, object::genf::STATE, int32_bits(3));
    // SAFETY: as above.
    unsafe {
        assert_eq!(int32_of(word_at(g, layout::GEN_STATE as usize)), 3);
    }
}

/// The CompareHint, TypeOf kind-id, and module layout facts for the T1 Core Unblock bundle.
#[test]
fn the_t1_unblock_exports_match_live_cells_and_hints() {
    use crate::profile::compare_bits;
    let iso = isolate(config(Dispatch::DEFAULT, false));
    let rt = &*iso.rt;
    let sym = crate::symbol::new_symbol(rt, UNDEFINED);
    let big = crate::bigint::from_i128(rt, 7);
    let m = crate::module::new_module_record(rt);
    let env = object::new_context(rt, UNDEFINED, core::ptr::null(), 5);
    object::record_set(rt, m, object::modf::ENVIRONMENT, env);
    assert_eq!(
        layout::COMPARE_HINT_BOOLEAN,
        compare_bits(crate::frame::TRUE, crate::frame::FALSE)
    );
    assert_eq!(layout::COMPARE_HINT_SYMBOL, compare_bits(sym, sym));
    assert_eq!(
        layout::COMPARE_HINT_OTHER,
        compare_bits(int32_bits(1), crate::frame::NULL)
    );
    assert_eq!(layout::COMPARE_HINT_OTHER, compare_bits(sym, UNDEFINED));
    assert_eq!(layout::KIND_SYMBOL, kinds::SYMBOL.get());
    assert_eq!(layout::KIND_BIGINT, kinds::BIGINT.get());
    assert_eq!(layout::KIND_FUNCTION, kinds::FUNCTION.get());
    assert_eq!(layout::KIND_BOUND_FUNCTION, kinds::BOUND_FUNCTION.get());
    assert_eq!(layout::KIND_PROXY_CALLABLE, kinds::PROXY_CALLABLE.get());
    assert_eq!(layout::KIND_MODULE, kinds::MODULE.get());
    assert_eq!(layout::MODULE_ENVIRONMENT, object::modf::ENVIRONMENT as u32);
    assert_eq!(layout::MODULE_ENV_CELLS, crate::module::env::CELLS);
    // SAFETY: `sym`, `big`, and `m` are live cells of `iso`, which runs nothing.
    unsafe {
        let kind_of = |c: u64| ((c as usize + layout::KIND_BYTE as usize) as *const u8).read();
        assert_eq!(kind_of(sym), layout::KIND_SYMBOL);
        assert_eq!(kind_of(big), layout::KIND_BIGINT);
        assert_eq!(kind_of(m), layout::KIND_MODULE);
        assert_eq!(word_at(m, layout::MODULE_ENVIRONMENT as usize), env);
    }
}
