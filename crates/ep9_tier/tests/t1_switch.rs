//! Differential execution tests for inline `SwitchOnSmi` and `SwitchOnGeneratorState`
//! (T0 vs T1 Form N & Form T, `Dispatch::Match` & `Dispatch::Sibling`, GC stress, and R1
//! `leave_at`).
//!
//! These tests construct verified bytecode directly via `ep9_bytecode::UnitBuilder` /
//! `FunctionBuilder` so `Opcode::SwitchOnSmi` and `Opcode::SwitchOnGeneratorState` are exercised
//! on every edge case (linear scan <= 6, balanced binary search > 6, negative `base`,
//! `base = i32::MAX` overflow clamp, `i32::MIN`, non-int32 inputs, sparse/duplicate targets,
//! oversized tables > 256 falling back to `step1`, GV-7 accumulator preservation, and malformed
//! generator cold misses).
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

use ep9_baseline::{CompileRequest, Control, DataReg, TestControls, translate};
use ep9_bytecode::{
    CodeKind, FeedbackSlotKind, FunctionBuilder, FunctionFlags, FunctionId, FunctionKind,
    FunctionMeta, Instructions, UnitBuilder, UnitOptions, VerifiedUnit,
};
use ep9_vm::{Dispatch, Feedback, Isolate, IsolateConfig};
use t1::{HOST, Plan, isolate_of, layout, plan, seen, t0_isolate};

fn unit_opts() -> UnitOptions {
    UnitOptions {
        code_kind: CodeKind::Script,
        strict: false,
        typescript: None,
        engine_build_id: [0; 16],
        embed_source: false,
    }
}

/// Builds a verified unit whose global function `sw(x)` executes `SwitchOnSmi(table, base)` on
/// its parameter `a0`. Case `i` returns `case_values[i]` (or falls through when `None`), and the
/// fallthrough returns `default_ret`.
///
/// The script installs `sw` as a global so callers can invoke `sw(v)` repeatedly with arbitrary
/// JS values.
fn build_smi_switch_unit(base: i32, case_values: &[Option<i32>], default_ret: i32) -> VerifiedUnit {
    let mut ub = UnitBuilder::new("", unit_opts());
    ub.reserve(0, 2);
    let f_id = FunctionId(1);

    let mut sw = FunctionBuilder::new(FunctionMeta {
        kind: FunctionKind::Normal,
        flags: FunctionFlags::SIMPLE_PARAMETERS,
        name: Some("sw".into()),
        parent: Some(FunctionId(0)),
        parameter_count: 1,
        length: 1,
        outer_scope: None,
        source_start: 0,
        source_end: 0,
    });
    let a0 = sw.parameter(0);
    let (table, labels) = sw.jump_table(case_values.len() as u32);
    sw.ldar(a0).switch_on_smi(table, base);
    // Bind any `None` entries directly to the fallthrough instruction right after `SwitchOnSmi`.
    for (val, &lbl) in case_values.iter().zip(&labels) {
        if val.is_none() {
            sw.bind(lbl);
        }
    }
    sw.lda_smi(default_ret).return_();
    for (val, lbl) in case_values.iter().zip(labels) {
        if let Some(ret_v) = *val {
            sw.bind(lbl);
            sw.lda_smi(ret_v).return_();
        }
    }

    // Entry script installs `globalThis.sw = closure(1)`.
    let mut entry = FunctionBuilder::new(FunctionMeta::entry(CodeKind::Script, false, 0));
    let k_fn = entry.function_constant(f_id);
    let k_name = entry.string_constant("sw");
    let closure_slot = entry.feedback_slot(FeedbackSlotKind::CreateClosure);
    let store_slot = entry.feedback_slot(FeedbackSlotKind::StoreGlobal);
    entry
        .create_closure(k_fn, closure_slot, 0)
        .sta_global(k_name, store_slot)
        .lda_undefined()
        .return_();

    ub.set_function(FunctionId(0), entry.finish().expect("entry"));
    ub.set_function(f_id, sw.finish().expect("sw"));
    ub.finish().expect("verified unit")
}

/// Runs `install_unit` (which defines globals such as `sw`), then evaluates `driver` and returns
/// its display string or uncaught exception message.
fn run_with_driver(
    iso: &mut Isolate,
    install_unit: VerifiedUnit,
    driver: &str,
) -> Result<String, String> {
    let driver_unit =
        ep9_frontend::compile_script_with_completion(driver, ep9_frontend::Strictness::Sloppy)
            .expect("driver compiles");
    iso.with_cx(|cx| {
        cx.run_script(install_unit, "install.js")?;
        let v = cx.run_script(driver_unit, "driver.js")?;
        Ok(cx.display(v))
    })
    .map_err(|e| e.message)
}

/// Runs `install_unit` + `driver` across T0, T1 Form N (`Match`), T1 Form T (`Sibling`, unix),
/// and GC stress, asserting identical results and that `sw` compiled in T1.
fn assert_smi_switch_matches_t0(
    name: &str,
    install_unit: VerifiedUnit,
    driver: &str,
    want: &str,
    expect_inline: bool,
) {
    // T0 baseline
    plan(None);
    let t0_res = run_with_driver(&mut t0_isolate(), install_unit.clone(), driver);
    assert_eq!(t0_res, Ok(want.to_string()), "{name}: T0");

    let configs: &[(&str, Dispatch, Control, bool)] = if cfg!(unix) {
        &[
            ("Form N (Match)", Dispatch::Match, Control::Nested, false),
            ("Form N (GC)", Dispatch::Match, Control::Nested, true),
            (
                "Form T (Sibling)",
                Dispatch::Sibling,
                Control::Threaded,
                false,
            ),
            (
                "Form T (Sibling GC)",
                Dispatch::Sibling,
                Control::Threaded,
                true,
            ),
        ]
    } else {
        &[
            ("Form N (Match)", Dispatch::Match, Control::Nested, false),
            ("Form N (GC)", Dispatch::Match, Control::Nested, true),
        ]
    };

    for &(label, dispatch, control, gc_stress) in configs {
        plan(Some(Plan {
            control,
            count: true,
            ..Plan::default()
        }));
        let mut iso = isolate_of(dispatch, Feedback::FULL, gc_stress);
        let got = run_with_driver(&mut iso, install_unit.clone(), driver);
        let offers = seen();
        plan(None);
        assert_eq!(got, t0_res, "{name} [{label}]");
        assert!(
            offers
                .iter()
                .any(|s| s.function_id == 1 && s.result.is_ok()),
            "{name} [{label}]: sw did not compile: {offers:?}"
        );
    }

    // Confirm static translation classified `SwitchOnSmi` as inline vs `step1` fallback.
    let f = &install_unit.functions[1];
    let t = translate(&CompileRequest {
        bytecode: &f.bytecode,
        handlers: &f.handlers,
        constants: &f.constants,
        register_count: f.register_count,
        parameter_count: f.parameter_count,
        flags: 0,
        has_vector: true,
        debug: false,
        arch: HOST,
        control: Control::Nested,
        data: DataReg::Vector,
        count: false,
        layout: layout(),
        tests: TestControls::default(),
    })
    .expect("translates");
    if expect_inline {
        assert_eq!(
            t.share.step, 0,
            "{name}: expected inline SwitchOnSmi, got share={:?}",
            t.share
        );
    } else {
        assert_eq!(
            t.share.step, 1,
            "{name}: expected 1 step1 fallback for oversized SwitchOnSmi, got share={:?}",
            t.share
        );
    }
}

fn smi_driver(inputs_js: &str) -> String {
    // Wrap the loop in `go` and warm it on 1 element so both `go` and `sw` compile to T1
    // (including Form T direct calls under `Dispatch::Sibling`, avoiding long T0 loops in debug).
    format!(
        "
        function go(xs) {{
            let out = '';
            for (let i = 0; i < xs.length; i++) {{
                if (i) out += ',';
                out += sw(xs[i]);
            }}
            return out;
        }}
        go([0]);
        go({inputs_js});
        "
    )
}

#[test]
fn switch_on_smi_edge_cases_match_t0() {
    // 1. Small table (<= 6, linear scan) + non-int32 inputs + i32::MIN.
    let small = build_smi_switch_unit(0, &[Some(10), Some(20), Some(30), Some(40)], -1);
    let small_driver = smi_driver(
        "[0, 1, 2, 3, -1, 4, 1.5, -0.0, '0', undefined, NaN, null, {}, true, false,
          -2147483648, 2147483647, 2147483648, -2147483649]",
    );
    assert_smi_switch_matches_t0(
        "small linear + non-int32",
        small,
        &small_driver,
        "10,20,30,40,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1",
        true,
    );

    // 2. Binary search (> 6 cases) with negative base crossing 0 (-10..=9).
    let neg_cases: Vec<Option<i32>> = (0..20).map(|i| Some(100 + i)).collect();
    let neg_tree = build_smi_switch_unit(-10, &neg_cases, -999);
    let neg_driver =
        smi_driver("[-2147483648, -11, -10, -5, -1, 0, 1, 5, 9, 10, 2147483647, -0.0, 1.5, '0']");
    assert_smi_switch_matches_t0(
        "binary tree negative base",
        neg_tree,
        &neg_driver,
        "-999,-999,100,105,109,110,111,115,119,-999,-999,-999,-999,-999",
        true,
    );

    // 3. `base = i32::MAX` with 4 entries: only index 0 (i32::MAX) is reachable without overflow!
    let max_unit = build_smi_switch_unit(i32::MAX, &[Some(77), Some(88), Some(99), Some(111)], -7);
    let max_driver =
        smi_driver("[2147483647, 2147483646, -2147483648, -2147483647, 0, 2147483648, -0.0]");
    assert_smi_switch_matches_t0(
        "base i32::MAX clamp",
        max_unit,
        &max_driver,
        "77,-7,-7,-7,-7,-7,-7",
        true,
    );

    // 4. `base = i32::MIN` with 10 entries (binary search at the bottom of signed i32 range).
    let min_cases: Vec<Option<i32>> = (0..10).map(|i| Some(200 + i)).collect();
    let min_unit = build_smi_switch_unit(i32::MIN, &min_cases, -8);
    let min_driver = smi_driver(
        "[-2147483648, -2147483647, -2147483643, -2147483639, -2147483638, 0, 2147483647, -2147483649]",
    );
    assert_smi_switch_matches_t0(
        "base i32::MIN binary search",
        min_unit,
        &min_driver,
        "200,201,205,209,-8,-8,-8,-8",
        true,
    );

    // 5. Sparse & duplicate targets (many entries pointing to fallthrough `next`, and shared values).
    let sparse_cases = [
        Some(1),
        None,
        None,
        Some(2),
        None,
        None,
        None,
        Some(2),
        None,
        Some(9),
    ];
    let sparse_unit = build_smi_switch_unit(0, &sparse_cases, -5);
    let sparse_driver = smi_driver("[-1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]");
    assert_smi_switch_matches_t0(
        "sparse + duplicate targets",
        sparse_unit,
        &sparse_driver,
        "-5,1,-5,-5,2,-5,-5,-5,2,-5,9,-5",
        true,
    );

    // 6. All entries point to `next` (0-case inline jump keeps SiteTable PC strictly rising).
    let all_next = build_smi_switch_unit(0, &[None, None, None], 55);
    let all_next_driver = smi_driver("[0, 1, 2, 3, 'x']");
    assert_smi_switch_matches_t0(
        "all entries to next",
        all_next,
        &all_next_driver,
        "55,55,55,55,55",
        true,
    );

    // 7. Oversized table (300 > SWITCH_INLINE_MAX = 256): falls back cleanly to `step1`.
    let big_cases: Vec<Option<i32>> = (0..300).map(|i| Some(1000 + i)).collect();
    let big_unit = build_smi_switch_unit(0, &big_cases, -3);
    let big_driver = smi_driver("[-1, 0, 1, 150, 255, 256, 299, 300, 1.5, '0', undefined]");
    assert_smi_switch_matches_t0(
        "oversized 300 fallback to step1",
        big_unit,
        &big_driver,
        "-3,1000,1001,1150,1255,1256,1299,-3,-3,-3,-3",
        false,
    );
}

#[test]
fn switch_on_smi_r1_leave_at_each_offset() {
    let cases: Vec<Option<i32>> = (0..10).map(|i| Some(50 + i)).collect();
    let u = build_smi_switch_unit(-5, &cases, -1);
    let driver = "
        sw(0);
        const xs = [-6, -5, 0, 4, 5, 1.5, -0.0];
        let out = '';
        for (let i = 0; i < xs.length; i++) { if (i) out += ','; out += sw(xs[i]); }
        out;
    ";
    let want = "-1,50,55,59,-1,-1,-1";

    for insn in Instructions::new(&u.functions[1].bytecode) {
        let off = insn.expect("decodes").offset;
        for (dispatch, control) in if cfg!(unix) {
            vec![
                (Dispatch::Match, Control::Nested),
                (Dispatch::Sibling, Control::Threaded),
            ]
        } else {
            vec![(Dispatch::Match, Control::Nested)]
        } {
            plan(Some(Plan {
                only: Some(1),
                leave_at: Some(off),
                control,
                ..Plan::default()
            }));
            let mut iso = isolate_of(dispatch, Feedback::FULL, false);
            let got = run_with_driver(&mut iso, u.clone(), driver);
            plan(None);
            assert_eq!(
                got,
                Ok(want.to_string()),
                "{dispatch:?} {control:?} off={off}"
            );
        }
    }
}

/// Builds a synthetic verified unit with an `ASYNC`-flagged function `probe(g)` that:
/// 1. Loads `sentinel` (`777`) into `Acc` (to test GV-7 / M2-P2-GEN-ACC accumulator preservation).
/// 2. Executes `SwitchOnGeneratorState(a0, T)` with `n_states` targets.
///    - Fallthrough (`a0 === undefined`): returns `Acc` directly (must be `777`!).
///    - Target `i`: returns `Acc + (i + 1) * 1000` (proving BOTH the exact jump target `i` AND
///      that `Acc` was still `777` on entry to target `i`!).
///
/// Also tests malformed inputs (non-generator `42`, `{}` -> cold `miss` -> `step1` throws exact
/// T0 `"ep9 internal error: SwitchOnGeneratorState of a non-generator"`).
fn build_gen_switch_probe_unit(n_states: u32) -> VerifiedUnit {
    let mut ub = UnitBuilder::new("", unit_opts());
    ub.reserve(0, 2);
    let f_id = FunctionId(1);

    let mut fb = FunctionBuilder::new(FunctionMeta {
        kind: FunctionKind::Normal,
        flags: FunctionFlags::SIMPLE_PARAMETERS | FunctionFlags::ASYNC,
        name: Some("probe".into()),
        parent: Some(FunctionId(0)),
        parameter_count: 1,
        length: 1,
        outer_scope: None,
        source_start: 0,
        source_end: 0,
    });
    let a0 = fb.parameter(0);
    let (table, labels) = fb.jump_table(n_states);
    fb.lda_smi(777);
    fb.switch_on_generator_state(a0, table);
    // Initial call fallthrough: return Acc (must still be 777).
    fb.return_();
    for (i, lbl) in labels.into_iter().enumerate() {
        fb.bind(lbl);
        let add_slot = fb.feedback_slot(FeedbackSlotKind::BinaryOp);
        fb.add_smi(((i + 1) * 1000) as i32, add_slot).return_();
    }

    let mut entry = FunctionBuilder::new(FunctionMeta::entry(CodeKind::Script, false, 0));
    let k_fn = entry.function_constant(f_id);
    let k_name = entry.string_constant("probe");
    let closure_slot = entry.feedback_slot(FeedbackSlotKind::CreateClosure);
    let store_slot = entry.feedback_slot(FeedbackSlotKind::StoreGlobal);
    entry
        .create_closure(k_fn, closure_slot, 0)
        .sta_global(k_name, store_slot)
        .lda_undefined()
        .return_();

    ub.set_function(FunctionId(0), entry.finish().expect("entry"));
    ub.set_function(f_id, fb.finish().expect("probe"));
    ub.finish().expect("verified unit")
}

/// Builds a synthetic verified unit with an `ASYNC`-flagged function `stepper(n)` that does NOT
/// need `%Promise%` by passing a sync generator created from a tiny `function* mk()` as the
/// GENERATOR cell? No — `SuspendGenerator` checks that the generator belongs to the frame's own
/// function! Instead, we can verify GV-7 on resumed targets using `ep9_vm`'s `SwitchOnGeneratorState`
/// on a real sync generator object (`function*`) passed to `probe(g)`!
///
/// Look at `slow::switch_on_generator_state` (`interp/slow/generator.rs:112-133`):
/// It checks `is_generator(g)` and `g.STATE` (it does NOT check `g.FUNCTION == fp.FUNCTION`,
/// unlike `SuspendGenerator`/`ResumeGenerator`!).
/// So passing a freshly created sync generator `function* mk() { yield 1; }`:
/// - Before first `.next()`, `g.STATE == 0` (suspended-start)!
///   `probe(g)` MUST jump to `T[0]` with `Acc == 777` (returning `1777`) AND set `g.STATE = -2`
///   (`STATE_EXECUTING`)!
/// - Calling `probe(g)` a SECOND time on the same `g` (now `g.STATE == -2`, executing) MUST miss
///   to `step1` and throw `"ep9 internal error: a generator resumed in a state with no entry"`!
/// - Passing a closed generator (`const c = mk(); c.return();`, `c.STATE == -1`) MUST miss to
///   `step1` and throw `"ep9 internal error: a generator resumed in a state with no entry"`!
/// - Passing a generator suspended at `yield` #8 (`state == 8`, for a 10-state binary tree!) MUST
///   jump to `T[8]` with `Acc == 777` (returning `9777`)!
/// - Passing a generator suspended at `state == 10` (out of bounds for 10-state table) MUST miss
///   to `step1` and throw `"ep9 internal error: a generator resumed in a state with no entry"`!
/// - Passing `42` or `{}` MUST miss to `step1` and throw
///   `"ep9 internal error: SwitchOnGeneratorState of a non-generator"`!
#[test]
fn switch_on_generator_state_gv7_acc_and_malformed_misses_match_t0() {
    for n_states in [2u32, 10u32] {
        let u = build_gen_switch_probe_unit(n_states);
        let driver = format!(
            "
            function* mk() {{
                yield 0; yield 1; yield 2; yield 3; yield 4;
                yield 5; yield 6; yield 7; yield 8; yield 9;
                yield 10;
            }}
            function check(f) {{
                try {{ return 'ok:' + f(); }}
                catch (e) {{ return 'err:' + e.message; }}
            }}
            // Warm up probe so it compiles to T1 on call 1.
            probe(undefined);
            const g0 = mk(); // state 0 (suspended-start)
            const g_mid = mk();
            for (let i = 0; i < {mid_steps}; i++) g_mid.next(); // state {mid_steps}
            const g_closed = mk();
            g_closed.return(); // state -1
            const g_oob = mk();
            for (let i = 0; i < {n_states}; i++) g_oob.next(); // state {n_states} (out of bounds)
            [
                check(() => probe(undefined)),   // fallthrough: preserves Acc = 777
                check(() => probe(g0)),          // state 0 -> 1777, sets g0.STATE = executing (-2)
                check(() => probe(g0)),          // state -2 -> cold miss -> internal error
                check(() => g0.next()),          // proves T1 really stored STATE_EXECUTING (-2)!
                check(() => probe(g_mid)),       // state mid -> preserves Acc = 777
                check(() => probe(g_closed)),    // state -1 -> cold miss -> internal error
                check(() => probe(g_oob)),       // state == len -> cold miss -> internal error
                check(() => probe(42)),          // non-cell -> cold miss -> non-generator error
                check(() => probe({{}})),        // non-generator cell -> cold miss -> non-generator error
            ].join(' | ');
            ",
            mid_steps = if n_states == 2 { 1 } else { 8 },
        );

        plan(None);
        let want = run_with_driver(&mut t0_isolate(), u.clone(), &driver);
        let want_s = want.as_ref().expect("T0 succeeds");
        assert!(want_s.contains("ok:777"), "fallthrough acc: {want_s}");
        assert!(want_s.contains("ok:1777"), "state 0 acc: {want_s}");
        assert!(
            want_s.contains("Generator is already running"),
            "g0 marked executing: {want_s}"
        );
        assert!(
            want_s.contains("SwitchOnGeneratorState of a non-generator"),
            "non-gen error: {want_s}"
        );
        assert!(
            want_s.contains("a generator resumed in a state with no entry"),
            "bad state error: {want_s}"
        );

        let configs: &[(&str, Dispatch, Control, bool)] = if cfg!(unix) {
            &[
                ("Form N", Dispatch::Match, Control::Nested, false),
                ("Form N GC", Dispatch::Match, Control::Nested, true),
                ("Form T", Dispatch::Sibling, Control::Threaded, false),
                ("Form T GC", Dispatch::Sibling, Control::Threaded, true),
            ]
        } else {
            &[
                ("Form N", Dispatch::Match, Control::Nested, false),
                ("Form N GC", Dispatch::Match, Control::Nested, true),
            ]
        };

        for &(label, dispatch, control, gc_stress) in configs {
            plan(Some(Plan {
                only: Some(1),
                control,
                count: true,
                ..Plan::default()
            }));
            let mut iso = isolate_of(dispatch, Feedback::FULL, gc_stress);
            let got = run_with_driver(&mut iso, u.clone(), &driver);
            let offers = seen();
            plan(None);
            assert!(
                offers
                    .iter()
                    .any(|s| s.function_id == 1 && s.result.is_ok()),
                "n_states={n_states} [{label}]: probe did not compile: {offers:?}"
            );
            assert_eq!(got, want, "n_states={n_states} [{label}]");
        }
    }
}

/// Confirm `SwitchOnGeneratorState` compiles and falls back cleanly when given a synthetic > 256
/// state table, and throws the exact T0 error on bad state.
#[test]
fn switch_on_generator_state_oversized_falls_back_to_step1() {
    let u = build_gen_switch_probe_unit(300);
    let driver = "
        function* mk() { yield 0; }
        function check(f) { try { return 'ok:' + f(); } catch (e) { return 'err:' + e.message; } }
        probe(undefined);
        const g = mk();
        [check(() => probe(undefined)), check(() => probe(g)), check(() => probe(42))].join('|');
    ";
    plan(None);
    let want = run_with_driver(&mut t0_isolate(), u.clone(), driver);
    assert!(
        want.as_ref()
            .expect("T0")
            .starts_with("ok:777|ok:1777|err:"),
        "{want:?}"
    );
    for (dispatch, control) in if cfg!(unix) {
        vec![
            (Dispatch::Match, Control::Nested),
            (Dispatch::Sibling, Control::Threaded),
        ]
    } else {
        vec![(Dispatch::Match, Control::Nested)]
    } {
        plan(Some(Plan {
            only: Some(1),
            control,
            count: true,
            ..Plan::default()
        }));
        let mut iso = isolate_of(dispatch, Feedback::FULL, false);
        let got = run_with_driver(&mut iso, u.clone(), driver);
        let offers = seen();
        plan(None);
        assert!(
            offers
                .iter()
                .any(|s| s.function_id == 1 && s.result.is_ok())
        );
        assert_eq!(got, want, "{dispatch:?} {control:?}");
    }
    let f = &u.functions[1];
    let t = translate(&CompileRequest {
        bytecode: &f.bytecode,
        handlers: &f.handlers,
        constants: &f.constants,
        register_count: f.register_count,
        parameter_count: f.parameter_count,
        flags: ep9_baseline::request::flags::ASYNC,
        has_vector: true,
        debug: false,
        arch: HOST,
        control: Control::Nested,
        data: DataReg::Vector,
        count: false,
        layout: layout(),
        tests: TestControls::default(),
    })
    .expect("translates");
    assert_eq!(
        t.share.step, 1,
        "expected 1 step1 fallback for oversized SwitchOnGeneratorState, got share={:?}",
        t.share
    );
}

/// Ensure sync generators and async generators are STILL refused by T1 (never compiled).
#[test]
fn sync_and_async_generators_stay_refused() {
    let src = "
        function* g() { yield 1; yield 2; }
        let s = 0;
        for (const v of g()) s += v;
        s;
    ";
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("compiles");
    plan(Some(Plan::default()));
    let mut iso = isolate_of(Dispatch::Match, Feedback::FULL, false);
    let got = iso
        .with_cx(|cx| cx.run_script(unit, "g.js").map(|v| v.as_int32()))
        .expect("runs");
    let offers = seen();
    plan(None);
    assert_eq!(got, Some(3));
    let gen_offer = offers
        .iter()
        .find(|s| s.function_id == 1)
        .expect("generator offered");
    assert_eq!(gen_offer.result, Err("refused Generator".into()));
}

/// Negative control (like `t1_run::the_code_that_runs_is_t1`): proves that BOTH `SwitchOnSmi`
/// and `SwitchOnGeneratorState` genuinely execute compiled T1 machine code rather than T0.
#[test]
fn negative_control_proves_t1_runs_switches() {
    let smi = build_smi_switch_unit(0, &[Some(4), Some(8), Some(5)], 1);
    let smi_driver = "sw(0); sw(0) + ',' + sw(1) + ',' + sw(2) + ',' + sw(99);";
    plan(Some(Plan::default()));
    let normal = run_with_driver(
        &mut isolate_of(Dispatch::Match, Feedback::FULL, false),
        smi.clone(),
        smi_driver,
    );
    plan(None);
    assert_eq!(normal, Ok("4,8,5,1".into()));

    // With `tag_bits: 2`, T1's `int32_tag` has bit 1 set: `is_int32` compares unsigned >= tag,
    // so `0` and `1` fall through to default (`1 | 2 = 3`) while `2` passes `is_int32` and jumps
    // to case 2 (`5 | 2 = 7`). This proves BOTH T1's `is_int32` guard and case jump executed!
    plan(Some(Plan {
        tag_bits: 2,
        ..Plan::default()
    }));
    let tagged = run_with_driver(
        &mut isolate_of(Dispatch::Match, Feedback::FULL, false),
        smi,
        smi_driver,
    );
    plan(None);
    assert_eq!(tagged, Ok("3,3,7,3".into()));

    let gen_u = build_gen_switch_probe_unit(4);
    let gen_driver = "
        function* mk() { yield 0; yield 1; yield 2; }
        probe(undefined);
        const g2 = mk(); g2.next(); g2.next(); // state 2
        probe(undefined) + ',' + probe(g2);
    ";
    plan(Some(Plan::default()));
    let g_normal = run_with_driver(
        &mut isolate_of(Dispatch::Match, Feedback::FULL, false),
        gen_u.clone(),
        gen_driver,
    );
    plan(None);
    assert_eq!(g_normal, Ok("777,3777".into()));

    // With `tag_bits: 2`, T1's `LdaSmi 777` (0x309) produces `779` (0x30b), preserved across
    // `SwitchOnGeneratorState` fallthrough AND resumed target 2 (`state == 2` passes `is_int32`
    // with `tag_bits: 2` and adds 3000 -> 3779)!
    plan(Some(Plan {
        tag_bits: 2,
        ..Plan::default()
    }));
    let g_tagged = run_with_driver(
        &mut isolate_of(Dispatch::Match, Feedback::FULL, false),
        gen_u,
        gen_driver,
    );
    plan(None);
    assert_eq!(g_tagged, Ok("779,3779".into()));
}

/// Verify `IsolateConfig` works cleanly under default build without extra flags.
#[test]
fn switch_unit_runs_on_default_isolate() {
    let u = build_smi_switch_unit(0, &[Some(1), Some(2)], 0);
    let mut iso = Isolate::new(IsolateConfig::default()).expect("isolate");
    let r = run_with_driver(&mut iso, u, "sw(1);");
    assert_eq!(r, Ok("2".into()));
}
