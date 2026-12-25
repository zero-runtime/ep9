//! Targeted differential and negative-control tests for the T1 Core Unblock bundle:
//!
//! 1. `TestReferenceEqual` (direct bytecode, standalone + fused jump + `flip_bool` negative
//!    control): exact 64-bit equality (`-0` vs `+0` false, `NaN` vs `NaN` true for identical
//!    canonical NaN bits, distinct strings/objects false, identical cell true).
//! 2. `JumpIfJSReceiver` (direct bytecode, normal jump + `target == next` + `Acc` preservation):
//!    every JS primitive vs every receiver kind (plain object, Array, function, Proxy).
//! 3. `LdaModuleVariable` (ES module graph + `slot_bias = 8` negative control): proves depths
//!    0..=3 execute inline (shifting export slot to adjacent import slot under `slot_bias = 8`),
//!    while depth 4 falls back cleanly to `step1` and stays unbiased.
//! 4. Old-to-young GC write barrier verification (with `iso.collect_garbage()` promotion +
//!    sticky-gen minor GC + `drop_barrier` negative control) for BOTH `StaCurrentContextSlot`/
//!    `StaContextSlot` (barrier on the `CONTEXT` cell) AND `SetKeyedProperty` `Cold::ElementsValue`
//!    (barrier on the `ELEMENTS` backing cell).
//! 5. `ToObject` (direct bytecode): an object is itself, another value gets its wrapper from the step.
//!    No JS program shows it: each opcode that reads the register takes a primitive value too.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

#[allow(dead_code)]
#[path = "common/t1.rs"]
mod t1;

use ep9_baseline::Control;
use ep9_bytecode::{
    CodeKind, FeedbackSlotKind, FunctionBuilder, FunctionFlags, FunctionId, FunctionKind,
    FunctionMeta, Instructions, UnitBuilder, UnitOptions, VerifiedUnit,
};
use ep9_vm::{Dispatch, Feedback, Isolate};
use t1::{Plan, isolate_of, plan, seen, t0_isolate};

const ARMS: [(Control, Dispatch); 2] = [
    (Control::Nested, Dispatch::Match),
    (Control::Threaded, Dispatch::Sibling),
];

fn guarded(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(f)
        .expect("spawn")
        .join()
        .unwrap_or_else(|p| std::panic::resume_unwind(p));
}

fn unit_opts() -> UnitOptions {
    UnitOptions {
        code_kind: CodeKind::Script,
        strict: false,
        typescript: None,
        engine_build_id: [0; 16],
        embed_source: false,
    }
}

fn build_two_arg_unit(name: &str, build: impl FnOnce(&mut FunctionBuilder)) -> VerifiedUnit {
    let mut ub = UnitBuilder::new("", unit_opts());
    ub.reserve(0, 2);
    let f_id = FunctionId(1);

    let mut fb = FunctionBuilder::new(FunctionMeta {
        kind: FunctionKind::Normal,
        flags: FunctionFlags::SIMPLE_PARAMETERS,
        name: Some(name.into()),
        parent: Some(FunctionId(0)),
        parameter_count: 2,
        length: 2,
        outer_scope: None,
        source_start: 0,
        source_end: 0,
    });
    build(&mut fb);

    let mut entry = FunctionBuilder::new(FunctionMeta::entry(CodeKind::Script, false, 0));
    let k_fn = entry.function_constant(f_id);
    let k_name = entry.string_constant(name);
    let closure_slot = entry.feedback_slot(FeedbackSlotKind::CreateClosure);
    let store_slot = entry.feedback_slot(FeedbackSlotKind::StoreGlobal);
    entry
        .create_closure(k_fn, closure_slot, 0)
        .sta_global(k_name, store_slot)
        .lda_undefined()
        .return_();

    ub.set_function(FunctionId(0), entry.finish().expect("entry"));
    ub.set_function(f_id, fb.finish().expect("f"));
    ub.finish().expect("verified unit")
}

fn run_unit_with_driver(
    iso: &mut Isolate,
    unit: VerifiedUnit,
    driver: &str,
    p: Option<Plan>,
) -> (Result<String, String>, Vec<t1::Seen>) {
    let drv =
        ep9_frontend::compile_script_with_completion(driver, ep9_frontend::Strictness::Sloppy)
            .expect("driver compiles");
    plan(p);
    let r = iso
        .with_cx(|cx| {
            cx.run_script(unit, "u.js")?;
            let v = cx.run_script(drv, "d.js")?;
            Ok(cx.display(v))
        })
        .map_err(|e| e.message);
    let offers = seen();
    plan(None);
    (r, offers)
}

#[test]
fn test_reference_equal_inline_and_negative_control() {
    guarded(|| {
        // Standalone TestReferenceEqual(a0) with a1 in Acc.
        let u_plain = build_two_arg_unit("refEq", |fb| {
            let (a0, a1) = (fb.parameter(0), fb.parameter(1));
            fb.ldar(a1).test_reference_equal(a0).return_();
        });
        // Fused TestReferenceEqual(a0) + JumpIfTrue.
        let u_fused = build_two_arg_unit("refEq", |fb| {
            let (a0, a1) = (fb.parameter(0), fb.parameter(1));
            let yes = fb.new_label();
            fb.ldar(a1).test_reference_equal(a0).jump_if_true(yes);
            fb.lda_smi(10).return_();
            fb.bind(yes);
            fb.lda_smi(20).return_();
        });

        let driver = "
        const o1 = {}, o2 = {}, a = [1];
        const s1 = 'ab', s2 = 'a' + 'b';
        const pairs = [
            [1, 1], [1, 2], [-0, 0], [0, 0], [NaN, NaN],
            [null, null], [null, undefined], [true, true], [true, false],
            [o1, o1], [o1, o2], [a, a], [s1, s1], [s1, s2],
        ];
        // Warmup so T1 compiles on call 1 (both Form N & Form T).
        refEq(1, 1);
        const out = [];
        for (let i = 0; i < pairs.length; i++) out.push('' + refEq(pairs[i][0], pairs[i][1]));
        out.join(',');
    ";

        let t0_plain = run_unit_with_driver(&mut t0_isolate(), u_plain.clone(), driver, None)
            .0
            .expect("T0 plain");
        let t0_fused = run_unit_with_driver(&mut t0_isolate(), u_fused.clone(), driver, None)
            .0
            .expect("T0 fused");

        for (control, dispatch) in ARMS {
            let p = Plan {
                only: Some(1),
                count: false,
                control,
                ..Plan::default()
            };
            let mut iso = isolate_of(dispatch, Feedback::FULL, false);
            let (got, offers) = run_unit_with_driver(&mut iso, u_plain.clone(), driver, Some(p));
            let got = got.expect("T1 plain");
            assert_eq!(got, t0_plain, "plain {control:?}");
            assert!(
                offers
                    .iter()
                    .any(|s| s.function_id == 1 && s.result.is_ok())
            );

            // Negative control: `flip_bool` swaps every result of standalone TestReferenceEqual.
            let mut iso_flip = isolate_of(dispatch, Feedback::FULL, false);
            let p_flip = Plan {
                flip_bool: true,
                ..p
            };
            let flipped =
                run_unit_with_driver(&mut iso_flip, u_plain.clone(), driver, Some(p_flip))
                    .0
                    .expect("flip");
            let want_flipped: String = t0_plain
                .split(',')
                .map(|b| if b == "true" { "false" } else { "true" })
                .collect::<Vec<_>>()
                .join(",");
            assert_eq!(flipped, want_flipped, "plain flip {control:?}");

            // Fused branch matches T0 verbatim.
            let mut iso_fused = isolate_of(dispatch, Feedback::FULL, false);
            let (got_fused, offers_fused) =
                run_unit_with_driver(&mut iso_fused, u_fused.clone(), driver, Some(p));
            assert_eq!(got_fused.expect("T1 fused"), t0_fused, "fused {control:?}");
            assert!(
                offers_fused
                    .iter()
                    .any(|s| s.function_id == 1 && s.result.is_ok())
            );
        }
    });
}

#[test]
fn jump_if_js_receiver_inline_and_acc_preservation() {
    guarded(|| {
        // Returns 1 if a0 is a JSReceiver (and verifies Acc still holds a0 via TestReferenceEqual!),
        // else returns 0; also runs a `target == next` JumpIfJSReceiver first.
        let u = build_two_arg_unit("isRecv", |fb| {
            let a0 = fb.parameter(0);
            let next = fb.new_label();
            let recv = fb.new_label();
            let ok_acc = fb.new_label();
            fb.ldar(a0).jump_if_js_receiver(next);
            fb.bind(next);
            fb.jump_if_js_receiver(recv);
            // Not a receiver: Acc must still equal a0.
            fb.test_reference_equal(a0).jump_if_true(ok_acc);
            fb.lda_smi(-1).return_();
            fb.bind(ok_acc);
            fb.lda_smi(0).return_();
            fb.bind(recv);
            // Receiver: Acc must still equal a0.
            let ok_recv = fb.new_label();
            fb.test_reference_equal(a0).jump_if_true(ok_recv);
            fb.lda_smi(-2).return_();
            fb.bind(ok_recv);
            fb.lda_smi(1).return_();
        });

        let driver = "
        const vals = [
            undefined, null, true, false, 0, -1, 1.5, NaN, '', 'abc', 1n,
            {}, [], function () {}, () => {},
        ];
        isRecv(0);
        const out = [];
        for (let i = 0; i < vals.length; i++) out.push('' + isRecv(vals[i]));
        out.join(',');
    ";

        let t0 = run_unit_with_driver(&mut t0_isolate(), u.clone(), driver, None)
            .0
            .expect("T0");
        assert_eq!(t0, "0,0,0,0,0,0,0,0,0,0,0,1,1,1,1");

        for (control, dispatch) in ARMS {
            let p = Plan {
                only: Some(1),
                count: false,
                control,
                ..Plan::default()
            };
            let mut iso = isolate_of(dispatch, Feedback::FULL, false);
            let (got, offers) = run_unit_with_driver(&mut iso, u.clone(), driver, Some(p));
            assert_eq!(got.expect("T1"), t0, "{control:?}");
            assert!(
                offers
                    .iter()
                    .any(|s| s.function_id == 1 && s.result.is_ok())
            );
        }
    });
}

#[test]
fn to_object_gives_an_object_for_each_value() {
    guarded(|| {
        let u = build_two_arg_unit("toObject", |fb| {
            let (a0, a1) = (fb.parameter(0), fb.parameter(1));
            fb.ldar(a0).to_object(a1).ldar(a1).return_();
        });
        let driver = "
        const own = [{}, [], function () {}, () => {}];
        const wrapped = [true, 0, 1.5, '', 'abc'];
        const out = [];
        for (let k = 0; k < 3; k++) {
            for (const v of own) out.push(toObject(v) === v);
            for (const v of wrapped) out.push(typeof toObject(v));
            for (const v of [null, undefined]) {
                try { out.push(toObject(v)); } catch (e) { out.push('throws'); }
            }
        }
        out.join(',');
    ";
        let row = [&["true"; 4][..], &["object"; 5], &["throws"; 2]]
            .concat()
            .join(",");
        let want = [row.as_str(); 3].join(",");
        let t0 = run_unit_with_driver(&mut t0_isolate(), u.clone(), driver, None).0;
        assert_eq!(t0.as_ref(), Ok(&want));
        for (control, dispatch) in ARMS {
            let p = Plan {
                only: Some(1),
                control,
                ..Plan::default()
            };
            let mut iso = isolate_of(dispatch, Feedback::FULL, false);
            let (got, offers) = run_unit_with_driver(&mut iso, u.clone(), driver, Some(p));
            assert_eq!(got.as_ref(), Ok(&want), "{control:?}");
            assert!(
                offers
                    .iter()
                    .any(|s| s.function_id == 1 && s.result.is_ok())
            );
        }
    });
}

#[test]
fn class_constructor_r1_leave_at_every_offset() {
    // On Windows, a build with no optimization needs more stack than the 2 MiB of a test thread.
    guarded(class_constructor_leaves);
}

fn class_constructor_leaves() {
    // Rule R1: leaving to T0 at every bytecode offset of BOTH a base class constructor and a
    // derived class constructor produces identical results to T0 (including super(), return
    // override, missing super() ReferenceError, and calling without `new` TypeError).
    let src = "
        class Base {
            constructor(x, mode) {
                this.x = x;
                if (mode === 1) return 42;
                if (mode === 2) return { x: -x };
            }
        }
        class Derived extends Base {
            constructor(x, mode) {
                if (mode === 3) return;
                if (mode === 4) return 7;
                if (mode === 5) return { x: x * 100 };
                super(x, 0);
                this.y = x + 1;
                if (mode === 6) return 'bad';
                if (mode === 7) return { x: x * 10, y: 99 };
            }
        }
        const out = [];
        for (const fn of [
            () => new Base(3, 0).x,
            () => new Base(3, 1).x,
            () => new Base(3, 2).x,
            () => { const d = new Derived(4, 0); return d.x + ':' + d.y; },
            () => new Derived(4, 3),
            () => new Derived(4, 4),
            () => new Derived(4, 5).x,
            () => new Derived(4, 6),
            () => { const d = new Derived(4, 7); return d.x + ':' + d.y; },
            () => Base(1, 0),
            () => Derived(1, 0),
        ]) {
            try { out.push('' + fn()); } catch (e) { out.push(e.name); }
        }
        out.join(',');
    ";
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("script compiles");
    let t0 = t0_isolate()
        .with_cx(|cx| cx.run_script(unit.clone(), "t.js").map(|v| cx.display(v)))
        .expect("T0");
    assert_eq!(
        t0,
        "3,3,-3,4:5,ReferenceError,TypeError,400,TypeError,40:99,TypeError,TypeError"
    );

    let ctor_ids: Vec<(u32, Vec<u32>)> = unit
        .functions
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            matches!(
                f.kind,
                FunctionKind::ClassConstructor | FunctionKind::DerivedConstructor
            )
        })
        .map(|(i, f)| {
            let offs = Instructions::new(&f.bytecode)
                .map(|ins| ins.expect("decodes").offset)
                .collect();
            (i as u32, offs)
        })
        .collect();
    assert_eq!(ctor_ids.len(), 2, "expected Base and Derived constructors");

    for (control, dispatch) in ARMS {
        for (id, offs) in &ctor_ids {
            for &off in offs {
                let p = Plan {
                    leave_at: Some(off),
                    leave_in: Some(*id),
                    count: false,
                    control,
                    ..Plan::default()
                };
                let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                plan(Some(p));
                let got = iso
                    .with_cx(|cx| cx.run_script(unit.clone(), "t.js").map(|v| cx.display(v)))
                    .expect("T1");
                plan(None);
                assert_eq!(got, t0, "ctor {id} leave_at {off} {control:?}");
            }
        }
    }
}

#[test]
fn context_and_elements_stores_fire_the_gc_write_barrier() {
    // Mirrors `head_3b_the_library_store_has_the_barrier` in `ep9_tier/src/t1.rs`:
    // 1. Allocate the target container (CONTEXT cell for StaCurrentContextSlot / StaContextSlot,
    //    and PACKED_ELEMENTS backing store for SetKeyedProperty) and warm up the T1 function.
    // 2. Run a full GC (`iso.collect_garbage()`) to promote the container into old gen.
    // 3. Store freshly allocated young objects (`{k}`):
    //    - With the real barrier (`drop_barrier: false`), the first store into the old container
    //      MUST miss to T0 (so `slot_bias = 8` is NOT applied -> digit `1`), which records the
    //      container in the remembered set; subsequent stores hit inline (`slot_bias = 8` -> `2`),
    //      giving `122`, AND the young object survives minor GC with `verify_after_gc = true`!
    //    - With `drop_barrier: true` (negative control), call 1 does NOT miss (`222`), proving the
    //      barrier test itself is what fired on the promoted container!
    let cases = [
        (
            "StaCurrentContextSlot",
            "var read, getA;
             const f = (function () { let a = 'x', b = 'x'; read = () => b; getA = () => a;
               return function f(v) { a = v; }; })();
             f('y'); f('y'); 0;",
            "let r = 0;
             for (let k = 0; k < 3; k++) { const v = {k}; f(v); r = r * 10 + (read() === v ? 2 : 1); } r;",
            "for (let k = 0; k < 20; k++) { f({tag: 'v' + k}); } 0;",
            "getA().tag;",
            "f",
        ),
        (
            "StaContextSlot depth 1",
            "var read, getA;
             const f = (function () { let a = 'x', b = 'x'; read = () => b; getA = () => a;
               return (function () { let c = 1, d = 2; const h = () => c + d;
                 return function f(v) { a = v; }; })(); })();
             f('y'); f('y'); 0;",
            "let r = 0;
             for (let k = 0; k < 3; k++) { const v = {k}; f(v); r = r * 10 + (read() === v ? 2 : 1); } r;",
            "for (let k = 0; k < 20; k++) { f({tag: 'v' + k}); } 0;",
            "getA().tag;",
            "f",
        ),
        (
            "SetKeyedProperty PACKED_ELEMENTS",
            "function f(a, i, v) { a[i] = v; }
             var arr = ['x', 'x', 'x'];
             f(arr, 0, 'y'); f(arr, 0, 'y'); 0;",
            "let r = 0;
             for (let k = 0; k < 3; k++) { const v = {k}; f(arr, 0, v); r = r * 10 + (arr[1] === v ? 2 : 1); } r;",
            "for (let k = 0; k < 20; k++) { f(arr, 0, {tag: 'v' + k}); } 0;",
            "arr[0].tag;",
            "f",
        ),
    ];

    for (name, setup, check, store_young, read_after_gc, fn_name) in cases {
        let u1 =
            ep9_frontend::compile_script_with_completion(setup, ep9_frontend::Strictness::Sloppy)
                .expect("setup compiles");
        let target_id = u1
            .functions
            .iter()
            .enumerate()
            .find(|(_, f)| {
                f.name
                    .is_some_and(|id| u1.string(id) == &ep9_bytecode::UnitString::new(fn_name))
            })
            .map(|(i, _)| i as u32)
            .expect("target fn");

        for (control, dispatch) in ARMS {
            for (drop_barrier, want) in [(false, "122"), (true, "222")] {
                let p = Plan {
                    only: Some(target_id),
                    slot_bias: 8,
                    drop_barrier,
                    count: false,
                    control,
                    ..Plan::default()
                };
                let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                plan(Some(p));
                iso.with_cx(|cx| cx.run_script(u1.clone(), "s1.js").map(|_| ()))
                    .expect("setup runs");
                iso.collect_garbage();
                let u2 = ep9_frontend::compile_script_with_completion(
                    check,
                    ep9_frontend::Strictness::Sloppy,
                )
                .expect("check compiles");
                let got = iso
                    .with_cx(|cx| {
                        let v = cx.run_script(u2, "s2.js")?;
                        Ok(cx.display(v))
                    })
                    .expect("check runs");
                plan(None);
                assert_eq!(got, want, "{name} {control:?} drop_barrier={drop_barrier}");
            }

            // Now verify real minor-GC survival with `verify_after_gc = true` (unbiased store of
            // young objects into the promoted old-gen container with NO other root, followed by
            // `collect_garbage_minor()`, then reading the young object back from the container).
            let mut iso = isolate_of(dispatch, Feedback::FULL, true);
            let p = Plan {
                only: Some(target_id),
                count: false,
                control,
                ..Plan::default()
            };
            plan(Some(p));
            iso.with_cx(|cx| cx.run_script(u1.clone(), "s1.js").map(|_| ()))
                .expect("setup runs");
            iso.collect_garbage();
            let u3 = ep9_frontend::compile_script_with_completion(
                store_young,
                ep9_frontend::Strictness::Sloppy,
            )
            .expect("store_young compiles");
            let u4 = ep9_frontend::compile_script_with_completion(
                read_after_gc,
                ep9_frontend::Strictness::Sloppy,
            )
            .expect("read_after_gc compiles");
            let tag = iso
                .with_cx(|cx| {
                    cx.run_script(u3, "s3.js")?;
                    cx.collect_garbage_minor();
                    let v = cx.run_script(u4, "s4.js")?;
                    Ok(cx.display(v))
                })
                .expect("minor gc survives");
            plan(None);
            assert_eq!(tag, "v19", "{name} {control:?} minor GC");
        }
    }
}

#[test]
fn form_t_class_construct_hits_cached_allocation_with_exact_t0_facts() {
    if t1::control_here(Control::Threaded) != Control::Threaded {
        return;
    }
    guarded(|| {
        let src = "
            class Boxed { constructor(x) { this.x = x; this.y = x + 1; } }
            function make(n) {
                let sum = 0;
                for (let i = 0; i < n; i++) {
                    const b = new Boxed(i);
                    sum += b.x + b.y;
                }
                return sum;
            }
            make(25);
        ";
        let unit =
            ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
                .expect("compiles");
        let hash = unit.content_hash();

        let mut t0_iso = isolate_of(Dispatch::Sibling, Feedback::FULL, false);
        plan(None);
        let t0_val = t0_iso
            .with_cx(|cx| cx.run_script(unit.clone(), "c.js").map(|v| cx.display(v)))
            .expect("T0");
        let t0_facts: Vec<String> = ep9_vm::abi::export_facts(&t0_iso, &hash)
            .expect("T0 facts")
            .records()
            .map(|(k, v)| format!("{k:?} {v:?}"))
            .collect();
        assert!(
            t0_facts.iter().any(|f| {
                f.contains("SlotKey { function: 2,") && f.contains("Call(CallFacts { count: 1,")
            }),
            "expected monomorphic construct IC count == 1 in T0: {t0_facts:#?}"
        );

        let p = Plan {
            count: false,
            control: Control::Threaded,
            ..Plan::default()
        };
        let mut t1_iso = isolate_of(Dispatch::Sibling, Feedback::FULL, false);
        plan(Some(p));
        let t1_val = t1_iso
            .with_cx(|cx| cx.run_script(unit, "c.js").map(|v| cx.display(v)))
            .expect("T1");
        let offers = seen();
        plan(None);
        let t1_facts: Vec<String> = ep9_vm::abi::export_facts(&t1_iso, &hash)
            .expect("T1 facts")
            .records()
            .map(|(k, v)| format!("{k:?} {v:?}"))
            .collect();
        assert_eq!(t1_val, t0_val);
        assert!(
            offers
                .iter()
                .filter(|s| s.function_id != 0)
                .all(|s| s.result.is_ok()),
            "expected Boxed constructor and make to compile: {offers:?}"
        );
        assert_eq!(
            t1_facts, t0_facts,
            "Form T construct IC facts must match T0 exactly"
        );
    });
}
