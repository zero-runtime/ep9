//! End-to-end differential execution and GC stress tests for the **T1 Core Unblock Bundle**
//! (full `ep9_builtins::TABLE`, T0 vs T1 forced `--force-tier=baseline` and sampled
//! `--tier=baseline`, Form N `Dispatch::Match` and Form T `Dispatch::Sibling`, plus GC stress):
//!
//! 1. **Class constructors (`T1-CLASS-CTOR`)**: base & derived ES6 classes, hot loops,
//!    calling without `new` (including Form T direct call past the 64-unit record window via
//!    `call_frame` -> `call_push` -> `TypeError`, `.call()`, `.apply()`), derived missing
//!    `super()` (`ReferenceError`), returning primitive (`TypeError` in derived, `this` in base),
//!    returning object, private fields & methods, multi-level inheritance, `new.target`, and
//!    `Reflect.construct`.
//! 2. **Inline `truthy`, `TestTypeOf`, `TestEqualStrict`, `TestEqual`**: strings (empty, flat,
//!    rope, sliced), objects/arrays/functions/proxies, numbers (`0`, `-0`, `NaN`, `0.5`),
//!    BigInts, Symbols, callable vs non-callable `Proxy`, and `Other` literal.
//! 3. **Context ops (`PushContext`, `PopContext`, `LdaCurrentContext`, `StaCurrentContextSlot`,
//!    `StaContextSlot`)**: depths 0..=4 and old-gen context storing freshly allocated young
//!    objects under minor GC + `gc_stress = 1` + `verify_after_gc = true`.
//! 4. **`SetKeyedProperty` non-int32 elements**: old-gen `PACKED_ELEMENTS` and `HOLEY_ELEMENTS`
//!    arrays receiving freshly allocated young objects/strings/doubles/null/undefined under
//!    minor GC + `gc_stress`, `PACKED_INT32` widening, holes, and frozen arrays (strict & sloppy).
//! 5. **`LdaModuleVariable`**: sync live mutable bindings across depths 0..=4, top-level `await`
//!    modules, and TDZ `ReferenceError` before initialization.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use ep9_tier::{Permit, TierFlags, exec_options_for, report, set_permit};
use ep9_vm::{
    Args, CompileFailure, Cx, Dispatch, ExecOptions, Isolate, IsolateConfig, JsResult, Local,
    Preset,
};

thread_local! {
    static PRINT_LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn ensure_permit() {
    static PERMIT: OnceLock<()> = OnceLock::new();
    PERMIT.get_or_init(|| {
        let _ = set_permit(Permit::BUILD);
    });
}

fn report_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn capture_print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = Vec::with_capacity(args.len());
    for i in 0..args.len() {
        parts.push(cx.display(args.get(i)));
    }
    PRINT_LOG.with(|log| log.borrow_mut().push(parts.join(" ")));
    Ok(Local::undefined())
}

fn take_print_log() -> String {
    PRINT_LOG.with(|log| std::mem::take(&mut *log.borrow_mut()).join("\n"))
}

const FORCE: TierFlags = TierFlags {
    t1: false,
    force: true,
};

const SAMPLED: TierFlags = TierFlags {
    t1: true,
    force: false,
};

/// Takes the budget past the initial 64-unit call record window so entry 23 (`call_frame`) takes
/// direct calls immediately in Form T.
const PAST_THE_WINDOW: &str = "for (let _w = 0; _w < 100; _w++);";

fn make_isolate(dispatch: Dispatch, flags: Option<TierFlags>, gc_stress: bool) -> Isolate {
    ensure_permit();
    let exec = match flags {
        Some(f) => exec_options_for(Preset::JIT, f, dispatch).expect("T1 exec options"),
        None => ExecOptions::jit(),
    };
    let mut cfg = IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    if gc_stress {
        cfg.heap.gc_stress = 1;
        cfg.heap.verify_after_gc = true;
    }
    let mut iso = Isolate::new_with(cfg, exec).expect("isolate");
    iso.register_host_function("print", 1, capture_print);
    iso
}

fn run_script(
    dispatch: Dispatch,
    flags: Option<TierFlags>,
    gc_stress: bool,
    src: &str,
) -> Result<String, String> {
    take_print_log();
    let unit = ep9_frontend::compile_script(src, ep9_frontend::Strictness::Sloppy)
        .unwrap_or_else(|e| panic!("script compiles: {e:?}"));
    let mut iso = make_isolate(dispatch, flags, gc_stress);
    let res = iso
        .with_cx_checkpoint(|cx| cx.run_script(unit, "t.js").map(|_| ()))
        .map_err(|e| e.message);
    let log = take_print_log();
    let unhandled = iso.take_unhandled_rejections();
    assert!(
        unhandled.is_empty(),
        "unexpected unhandled promise rejections: {unhandled:?}"
    );
    res.map(|()| log)
}

fn guarded<T: Send + 'static>(mib: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel();
    let h = std::thread::Builder::new()
        .stack_size(mib << 20)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(120)) {
        Ok(v) => v,
        Err(RecvTimeoutError::Timeout) => panic!("time guard: no result after 120 s"),
        Err(RecvTimeoutError::Disconnected) => match h.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!("worker sends before ending"),
        },
    }
}

/// Whether `Dispatch::Sibling` grows the native stack on T0 calls in this build (plain debug
/// `opt-level = 0`, not `.github/ci-debug-fast.toml` where `ep9_vm` is at `opt-level = 2`).
fn sibling_nests_in_t0() -> bool {
    #[cfg(not(debug_assertions))]
    {
        false
    }
    #[cfg(debug_assertions)]
    {
        static NESTS: OnceLock<bool> = OnceLock::new();
        *NESTS.get_or_init(|| {
            guarded(8, || {
                match std::panic::catch_unwind(|| {
                    let unit = ep9_frontend::compile_script(
                        "function leaf(x) { return x + 1; }
                         let s = 0; for (let i = 0; i < 100000; i++) s = leaf(s);",
                        ep9_frontend::Strictness::Sloppy,
                    )
                    .expect("probe compiles");
                    let cfg = IsolateConfig {
                        dispatch: Dispatch::Sibling,
                        ..IsolateConfig::default()
                    };
                    let mut iso = Isolate::new_with(cfg, ExecOptions::jit()).expect("isolate");
                    iso.with_cx(|cx| cx.run_script(unit, "probe.js").map(|_| ()))
                }) {
                    Ok(res) => {
                        assert!(res.is_ok(), "pure T0 sibling probe failed: {res:?}");
                        false
                    }
                    Err(e) => {
                        let msg = e
                            .downcast_ref::<String>()
                            .map(String::as_str)
                            .or_else(|| e.downcast_ref::<&str>().copied())
                            .unwrap_or("");
                        assert!(
                            msg.contains("ran out of native stack"),
                            "unexpected T0 sibling probe panic: {msg}"
                        );
                        true
                    }
                }
            })
        })
    }
}

fn assert_matches_t0(name: &str, src: &str, want: &str, run_sampled: bool, run_gc: bool) {
    let name = name.to_string();
    let src = src.to_string();
    let want = want.to_string();
    let sibling_nests = sibling_nests_in_t0();
    let _g = report_lock();
    guarded(16, move || {
        let t0 = run_script(Dispatch::Match, None, false, &src);
        assert_eq!(t0, Ok(want.clone()), "{name}: T0");

        let mut configs: Vec<(&str, Dispatch, TierFlags, bool)> =
            vec![("Form N force", Dispatch::Match, FORCE, false)];
        if run_sampled {
            configs.push(("Form N sampled", Dispatch::Match, SAMPLED, false));
        }
        if run_gc {
            configs.push(("Form N force GC", Dispatch::Match, FORCE, true));
        }
        if cfg!(unix) {
            configs.push(("Form T force", Dispatch::Sibling, FORCE, false));
            if run_sampled && !sibling_nests {
                configs.push(("Form T sampled", Dispatch::Sibling, SAMPLED, false));
            }
            if run_gc {
                configs.push(("Form T force GC", Dispatch::Sibling, FORCE, true));
            }
        }

        for (label, dispatch, flags, gc_stress) in configs {
            let before = report();
            let got = run_script(dispatch, Some(flags), gc_stress, &src);
            let after = report();
            assert_eq!(got, t0, "{name} [{label}]");
            if flags.force {
                assert!(
                    after.compiled > before.compiled,
                    "{name} [{label}]: expected T1 compilations ({} -> {})",
                    before.compiled,
                    after.compiled
                );
            }
        }
    });
}

#[test]
fn class_constructors_base_derived_direct_call_and_new_target() {
    let src = format!(
        "class Base {{
            #tag;
            constructor(x, mode) {{
                this.x = x;
                this.nt = new.target.name;
                this.#tag = 'b:' + x;
                if (mode === 'prim') return 123;
                if (mode === 'obj') return {{ x: -x, nt: 'override' }};
            }}
            tag() {{ return this.#tag; }}
        }}

        class Mid extends Base {{
            constructor(x, mode) {{
                if (mode === 'no-super-undef') return;
                if (mode === 'no-super-prim') return 99;
                if (mode === 'no-super-obj') return {{ x: x * 100, nt: 'mid-bypass' }};
                super(x, 'none');
                this.mid = x * 2;
                if (mode === 'after-super-prim') return 'nope';
                if (mode === 'after-super-obj') return {{ x: x * 10, nt: 'mid-override' }};
            }}
        }}

        class Leaf extends Mid {{
            #leaf;
            constructor(x) {{
                super(x, 'none');
                this.#leaf = x * 3;
            }}
            info() {{ return [this.x, this.mid, this.#leaf, this.nt, this.tag()].join('/'); }}
        }}

        // Hot loop inside a compiled function so Form T runs in T1 even at opt-level = 0.
        function runHot() {{
            {PAST_THE_WINDOW}
            let sum = 0;
            for (let i = 0; i < 20; i++) {{
                const b = new Base(i, 'none');
                const m = new Mid(i, 'none');
                const l = new Leaf(i);
                sum += b.x + m.mid + l.x;
            }}
            return sum;
        }}
        print('hot:' + runHot());

        // Calling compiled class constructors WITHOUT `new` through direct call (Form T
        // `call_frame` must reject `is_class_constructor()`!), indirect call, `.call`, `.apply`.
        function directCallBase() {{ return Base(1, 'none'); }}
        function directCallMid() {{ return Mid(1, 'none'); }}
        const callResults = [];
        for (const f of [
            directCallBase,
            directCallBase,
            directCallMid,
            directCallMid,
            () => Base.call(null, 1),
            () => Mid.apply(null, [1]),
            () => {{ const c = Leaf; return c(1); }},
        ]) {{
            try {{ f(); callResults.push('ok'); }} catch (e) {{ callResults.push(e.name); }}
        }}
        print('no-new:' + callResults.join(','));

        // Base & derived return semantics + Reflect.construct + new.target.
        const out = [
            new Base(5, 'prim').x,
            new Base(5, 'obj').x,
            new Mid(6, 'no-super-obj').x,
            new Mid(7, 'after-super-obj').x,
            new Leaf(4).info(),
        ];
        for (const f of [
            () => new Mid(1, 'no-super-undef'),
            () => new Mid(1, 'no-super-prim'),
            () => new Mid(1, 'after-super-prim'),
        ]) {{
            try {{ f(); out.push('ok'); }} catch (e) {{ out.push(e.name); }}
        }}
        const rc = Reflect.construct(Base, [8, 'none'], Leaf);
        out.push(rc instanceof Leaf && rc.nt === 'Leaf' && rc.tag() === 'b:8');
        print('ret:' + out.join(','));"
    );
    let want = "hot:760\nno-new:TypeError,TypeError,TypeError,TypeError,TypeError,TypeError,TypeError\nret:5,-5,600,70,4/8/12/Leaf/b:4,ReferenceError,TypeError,TypeError,true";
    assert_matches_t0("class constructors", &src, want, true, true);
}

#[test]
fn truthy_typeof_equality_differential() {
    let src = "
        function truthyAll(v) {
            let r = 0;
            if (v) r += 1;
            if (!v) r += 2;
            r += !!v ? 4 : 0;
            return r;
        }
        const rope = '0123456789abcdef' + 'ghijklmnopqrstuv';
        const slice = rope.slice(4, 20);
        const emptySlice = rope.slice(7, 7);
        const tVals = [
            '', 'x', rope, slice, emptySlice,
            {}, [], () => {}, new Proxy({}, {}), new Proxy(() => {}, {}),
            0, -0, 1, -1, 0.5, Infinity, NaN,
            null, undefined, true, false, 0n, 1n, Symbol('t'),
        ];
        print('truthy:' + tVals.map(truthyAll).join(','));

        function typeTag(v) {
            const flags = [
                typeof v === 'undefined',
                typeof v === 'boolean',
                typeof v === 'number',
                typeof v === 'string',
                typeof v === 'symbol',
                typeof v === 'bigint',
                typeof v === 'function',
                typeof v === 'object',
                typeof v === 'weird',
            ];
            let idx = -1;
            for (let i = 0; i < flags.length; i++) if (flags[i]) idx = i;
            return idx;
        }
        const bound = (function () {}).bind(null);
        class C {}
        const toVals = [
            undefined, true, false, 0, -0, 1.5, NaN, '', rope, slice,
            Symbol('a'), 0n, 99n, () => {}, C, bound, new Proxy(() => {}, {}),
            null, {}, [], new Proxy({}, {}),
        ];
        print('typeof:' + toVals.map(typeTag).join(','));

        function eqS(a, b) { return a === b; }
        function eqL(a, b) { return a == b; }
        const o1 = { valueOf() { return 1; } }, o2 = {};
        const s1 = Symbol('s'), s2 = Symbol('s');
        const pairs = [
            [NaN, NaN], [-0, +0], [0, -0], [[], null], [null, []],
            [o1, o1], [o1, o2], [s1, s1], [s1, s2],
            [true, true], [true, false], [true, 1], [1, true],
            ['ab', 'a' + 'b'], [rope, '0123456789abcdefghijklmnopqrstuv'],
            [1n, 1n], [1n, 2n], [1n, 1],
            [null, undefined], [undefined, null], [0, null], [o1, 1], [o2, 'x'],
        ];
        // Run twice so feedback hints warm up on pass 1 and hit inline on pass 2.
        for (let pass = 0; pass < 2; pass++) {
            const s = pairs.map(([a, b]) => eqS(a, b) ? '1' : '0').join('');
            const l = pairs.map(([a, b]) => eqL(a, b) ? '1' : '0').join('');
            if (pass === 1) print('eq:' + s + '/' + l);
        }
    ";
    let want = "truthy:2,5,5,5,2,5,5,5,5,5,2,2,5,5,5,5,2,2,2,5,2,2,5,5\ntypeof:0,1,1,2,2,2,2,3,3,3,4,5,5,6,6,6,6,7,7,7,7\neq:01100101010001110000000/01100101010111110111010";
    assert_matches_t0("truthy + typeof + eq", src, want, true, true);
}

#[test]
fn context_and_keyed_elements_old_to_young_gc_stress() {
    // Promotes contexts and PACKED_ELEMENTS / HOLEY_ELEMENTS arrays via allocation pressure,
    // then stores freshly allocated young objects & strings across repeated GC cycles.
    let src = "
        function makeCtxStore() {
            let d2 = { v: 'init2' };
            const r2 = () => d2;
            return (function () {
                let d1 = { v: 'init1' };
                const r1 = () => d1;
                return function step(i) {
                    let d0 = { v: 'local' + i };
                    const r0 = () => d0;
                    d0 = { v: 'c0:' + i };
                    d1 = { v: 'c1:' + i };
                    d2 = { v: 'c2:' + i };
                    return r0().v + '|' + r1().v + '|' + r2().v;
                };
            })();
        }

        function setElem(a, i, v) { a[i] = v; }
        function setStrict(a, i, v) { 'use strict'; a[i] = v; }

        function runStress() {
            const ctxStep = makeCtxStore();
            const packed = ['a', 'b', 'c'];
            const holey = ['x', , 'z'];
            const ints = [1, 2, 3];
            const frozen = Object.freeze(['f0', 'f1']);

            // Warm up T1 functions.
            ctxStep(0);
            setElem(packed, 0, 'w0');
            setElem(holey, 0, 'h0');
            setElem(ints, 0, 9);

            // Allocation wave to age the context cells and ELEMENTS backing stores into old gen.
            let trash = 0;
            for (let g = 0; g < 80; g++) {
                const tmp = { g, s: 'garbage_' + g };
                trash += tmp.g;
            }

            // Store freshly allocated young objects & strings into old-gen contexts & arrays.
            let lastCtx = '';
            let nullWrites = 0, undefWrites = 0;
            for (let i = 1; i <= 16; i++) {
                lastCtx = ctxStep(i);
                setElem(packed, 0, { k: 'p' + i });
                setElem(packed, 1, 'str' + i);
                setElem(packed, 2, i + 0.5);
                setElem(holey, 0, { h: i });
                setElem(holey, 2, i % 2 === 0 ? null : undefined);
                if (i % 2 === 0 && holey[2] === null) nullWrites++;
                if (i % 2 === 1 && holey[2] === undefined) undefWrites++;
                // Interleaved garbage allocation to force minor GC cycles.
                const g = [i, 'g' + i, { n: i }];
                trash += g[0];
            }

            // Widening PACKED_INT32 -> PACKED_ELEMENTS, hole store, and frozen strict/sloppy.
            setElem(ints, 1, { w: 42 });
            setElem(ints, 2, 'ok');
            setElem(holey, 1, 'filled');
            setElem(frozen, 0, 'bad');
            let frozenErr = 'none';
            try { setStrict(frozen, 0, 'bad'); } catch (e) { frozenErr = e.name; }

            print('ctx:' + lastCtx);
            print('packed:' + packed[0].k + ',' + packed[1] + ',' + packed[2]);
            print('holey:' + holey[0].h + ',' + holey[1] + ',' + String(holey[2]) + ',' + nullWrites + '/' + undefWrites);
            print('ints:' + ints[0] + ',' + ints[1].w + ',' + ints[2]);
            print('frozen:' + frozen[0] + ',' + frozenErr + ',' + (trash > 0));
        }
        runStress();
    ";
    let want = "ctx:c0:16|c1:16|c2:16\npacked:p16,str16,16.5\nholey:16,filled,null,8/8\nints:9,42,ok\nfrozen:f0,TypeError,true";
    assert_matches_t0("context & elements GC stress", src, want, true, true);
}

#[test]
fn lda_module_variable_depths_tla_and_tdz() {
    let _g = report_lock();
    guarded(16, move || {
        let run_mod_graph = |dispatch: Dispatch,
                             flags: Option<TierFlags>,
                             gc_stress: bool,
                             entry_name: &str,
                             sources: &[(&str, &str)]|
         -> Result<String, String> {
            take_print_log();
            let map: HashMap<&str, &str> = sources.iter().copied().collect();
            let entry_unit = ep9_frontend::compile_module(map[entry_name])
                .unwrap_or_else(|e| panic!("module {entry_name} compiles: {e:?}"));
            let mut iso = make_isolate(dispatch, flags, gc_stress);
            let mut resolve = |_referrer: &str, spec: &str| -> Result<String, String> {
                map.contains_key(spec)
                    .then(|| spec.to_string())
                    .ok_or_else(|| format!("unknown module {spec}"))
            };
            let mut load = |name: &str| -> Result<ep9_bytecode::VerifiedUnit, CompileFailure> {
                let src = map
                    .get(name)
                    .ok_or_else(|| CompileFailure::Syntax(format!("missing module {name}")))?;
                ep9_frontend::compile_module(src)
                    .map_err(|e| CompileFailure::Syntax(format!("{e:?}")))
            };
            let res = iso
                .with_cx_checkpoint(|cx| {
                    cx.run_module(entry_unit, entry_name, &mut resolve, &mut load)
                        .map(|_| ())
                })
                .map_err(|e| e.message);
            let log = take_print_log();
            let unhandled = iso.take_unhandled_rejections();
            assert!(unhandled.is_empty(), "unhandled rejections: {unhandled:?}");
            res.map(|()| log)
        };

        // 1. Live mutable import + local export read at depths 0, 1, 2, 3 (inline) and 4 (step1)
        //    + hoisted function triggering TDZ ReferenceError before `let late` initializes!
        let sync_mods = [
            (
                "dep.mjs",
                "export let count = 10;
                 export function bump(d) { count += d; return count; }",
            ),
            (
                "main.mjs",
                "import { count, bump } from 'dep.mjs';
                 export let local = 5;
                 function readLate() { return late; }
                 let tdzErr = 'none';
                 try { readLate(); } catch (e) { tdzErr = e.name; }
                 export let late = 77;
                 const afterInit = readLate();

                 function d0() { return count + local; }
                 function d1() { let a = 1; const g = () => a; return count + local + g(); }
                 function d2() {
                     let a = 1; const g1 = () => a;
                     return (function () { let b = 2; const g2 = () => b; return count + local + g1() + g2(); })();
                 }
                 function d3() {
                     let a = 1; const g1 = () => a;
                     return (function () {
                         let b = 2; const g2 = () => b;
                         return (function () { let c = 3; const g3 = () => c; return count + local + g1() + g2() + g3(); })();
                     })();
                 }
                 function d4() {
                     let a = 1; const g1 = () => a;
                     return (function () {
                         let b = 2; const g2 = () => b;
                         return (function () {
                             let c = 3; const g3 = () => c;
                             return (function () {
                                 let d = 4; const g4 = () => d;
                                 return count + local + g1() + g2() + g3() + g4();
                             })();
                         })();
                     })();
                 }
                 const r1 = [d0(), d1(), d2(), d3(), d4()].join(',');
                 bump(5);
                 local = 20;
                 const r2 = [d0(), d1(), d2(), d3(), d4()].join(',');
                 print('tdz:' + tdzErr + ':' + afterInit);
                 print('mod:' + r1 + '|' + r2);",
            ),
        ];

        // 2. Async top-level await module reading imported & exported module variables across await.
        let tla_mods = [
            (
                "adep.mjs",
                "const base = await Promise.resolve(30);
                 export let val = base;
                 export function add(x) { val += x; }",
            ),
            (
                "amain.mjs",
                "import { val, add } from 'adep.mjs';
                 const a = val;
                 await Promise.resolve();
                 add(12);
                 const b = val;
                 print('tla:' + a + ':' + b);",
            ),
        ];

        for (name, entry, mods, want) in [
            (
                "sync module depths + TDZ",
                "main.mjs",
                &sync_mods[..],
                "tdz:ReferenceError:77\nmod:15,16,18,21,25|35,36,38,41,45",
            ),
            (
                "tla module variables",
                "amain.mjs",
                &tla_mods[..],
                "tla:30:42",
            ),
        ] {
            let t0 = run_mod_graph(Dispatch::Match, None, false, entry, mods);
            assert_eq!(t0, Ok(want.to_string()), "{name}: T0");

            let mut configs = vec![
                ("Form N force", Dispatch::Match, FORCE, false),
                ("Form N GC", Dispatch::Match, FORCE, true),
            ];
            if cfg!(unix) {
                configs.push(("Form T force", Dispatch::Sibling, FORCE, false));
                configs.push(("Form T GC", Dispatch::Sibling, FORCE, true));
            }
            for (label, dispatch, flags, gc_stress) in configs {
                let before = report().compiled;
                let got = run_mod_graph(dispatch, Some(flags), gc_stress, entry, mods);
                let after = report().compiled;
                assert_eq!(got, t0, "{name} [{label}]");
                assert!(after > before, "{name} [{label}]: expected T1 compiles");
            }
        }
    });
}

#[test]
fn t1_core_unblock_e2e_program_matches_t0() {
    let src = include_str!("e2e/scope/t1-core-unblock.js");
    let want = include_str!("e2e/scope/t1-core-unblock.out").trim_end();
    assert_matches_t0("e2e t1-core-unblock.js", src, want, true, true);
}
