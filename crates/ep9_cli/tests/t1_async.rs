//! Differential execution tests for T1 baseline JIT support of `async` functions (including
//! resume via `call::run_resumed`), direct calls into async callees, ES modules (sync and
//! top-level `await`), and inline `SwitchOnGeneratorState` / `SwitchOnSmi`.
//!
//! Runs with full `%Promise%` (`ep9_builtins::TABLE`), comparing T0 against T1 forced
//! (`--force-tier=baseline`) and sampled (`--tier=baseline`) across Form N (`Dispatch::Match`),
//! Form T (`Dispatch::Sibling`, unix), and GC stress.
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
/// direct calls immediately.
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

/// Runs `src` as a script with microtask checkpoint, returning captured `print(...)` lines (or
/// uncaught exception message). Also checks no unhandled promise rejection occurred.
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

/// Runs `src` across T0, Form N (`Dispatch::Match`), Form N GC stress, Form T
/// (`Dispatch::Sibling`, unix), and Form T GC stress, asserting identical output and that at
/// least one function compiled under T1.
fn assert_async_matches_t0(name: &str, src: &str, want: &str, run_gc: bool) {
    let _g = report_lock();
    let t0 = run_script(Dispatch::Match, None, false, src);
    assert_eq!(t0, Ok(want.to_string()), "{name}: T0");

    let mut configs = vec![("Form N (Match)", Dispatch::Match, false)];
    if run_gc {
        configs.push(("Form N (GC)", Dispatch::Match, true));
    }
    if cfg!(unix) {
        configs.push(("Form T (Sibling)", Dispatch::Sibling, false));
        if run_gc {
            configs.push(("Form T (Sibling GC)", Dispatch::Sibling, true));
        }
    }

    for (label, dispatch, gc_stress) in configs {
        let before = report().compiled;
        let got = run_script(dispatch, Some(FORCE), gc_stress, src);
        let after = report().compiled;
        assert_eq!(got, t0, "{name} [{label}]");
        assert!(
            after > before,
            "{name} [{label}]: expected T1 to compile async functions ({before} -> {after})"
        );
    }
}

/// Runs `f` on a worker thread with a fixed stack of `mib` MiB and a 60 s time guard.
fn guarded<T: Send + 'static>(mib: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel();
    let h = std::thread::Builder::new()
        .stack_size(mib << 20)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(60)) {
        Ok(v) => v,
        Err(RecvTimeoutError::Timeout) => panic!("time guard: no result after 60 s"),
        Err(RecvTimeoutError::Disconnected) => match h.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!("worker sends before ending"),
        },
    }
}

#[test]
fn async_functions_arrows_methods_multiple_awaits_in_loop() {
    let src = format!(
        "{PAST_THE_WINDOW}
        async function sumLoop(n) {{
            let s = 0;
            for (let i = 1; i <= n; i++) {{
                const a = await Promise.resolve(i);
                const b = await (i * 2);
                s += a + b;
            }}
            return s;
        }}
        const arrowLoop = async (n) => {{
            let s = 0;
            for (let i = 0; i < n; i++) {{
                s += await Promise.resolve(i * 3);
            }}
            return s;
        }};
        class Calc {{
            constructor(base) {{ this.base = base; }}
            async run(n) {{
                let t = this.base;
                for (let i = 0; i < n; i++) {{
                    t += await Promise.resolve(i + 1);
                }}
                return t;
            }}
        }}
        // 8 distinct await sites in one async function to exercise the binary-search tree
        // of `SwitchOnGeneratorState` (> 6 states).
        async function eightAwaits(x) {{
            let s = 0;
            s += await Promise.resolve(x + 1);
            s += await Promise.resolve(x + 2);
            s += await Promise.resolve(x + 3);
            s += await Promise.resolve(x + 4);
            s += await Promise.resolve(x + 5);
            s += await Promise.resolve(x + 6);
            s += await Promise.resolve(x + 7);
            s += await Promise.resolve(x + 8);
            return s;
        }}
        Promise.all([
            sumLoop(6),
            sumLoop(6),
            arrowLoop(5),
            new Calc(100).run(4),
            eightAwaits(10),
        ]).then((r) => print(r.join(',')));
        "
    );
    assert_async_matches_t0(
        "async loop + arrow + method + 8 awaits",
        &src,
        "63,63,30,110,116",
        true,
    );
}

#[test]
fn direct_call_form_t_sync_caller_to_async_callee() {
    guarded(8, || {
        let src = format!(
            "{PAST_THE_WINDOW}
            async function withAwait(x) {{
                const a = await Promise.resolve(x + 1);
                const b = await Promise.resolve(a * 2);
                return b;
            }}
            async function withoutAwait(x) {{
                return x * 5 + 3;
            }}
            // Sync caller directly invokes both async callees repeatedly past CALL_WINDOW.
            function syncCaller(n) {{
                const ps = [];
                for (let i = 0; i < n; i++) {{
                    ps.push(withAwait(i));
                    ps.push(withoutAwait(i));
                }}
                return ps;
            }}
            // Warm up once, then run a larger loop of direct calls from Form T -> Form T async.
            syncCaller(2);
            const ps = syncCaller(100);
            Promise.all(ps).then((vals) => {{
                let sum = 0;
                for (let i = 0; i < vals.length; i++) sum += vals[i];
                print(vals.length + ':' + sum);
            }});
            "
        );
        // sum_{i=0..99} ((i + 1)*2 + (5*i + 3)) = sum (7*i + 5) = 7*4950 + 500 = 35150.
        assert_async_matches_t0("direct call sync -> async", &src, "200:35150", false);
    });
}

#[test]
fn async_rejected_await_and_try_catch_finally() {
    let src = format!(
        "{PAST_THE_WINDOW}
        async function catchReject(x) {{
            try {{
                await Promise.reject('err:' + x);
                return 'unreachable';
            }} catch (e) {{
                return 'caught:' + e;
            }}
        }}
        async function uncaughtReject(x) {{
            const v = await Promise.resolve(x);
            await Promise.reject('fail:' + v);
            return 'never';
        }}
        async function tryReturnFinally(flag, log) {{
            try {{
                const v = await Promise.resolve(10);
                log.push('body:' + v);
                if (flag === 1) return v + 1;
                if (flag === 2) throw 'boom';
                return await Promise.resolve(v + 2);
            }} catch (e) {{
                log.push('catch:' + e);
                return 'handled:' + e;
            }} finally {{
                const f = await Promise.resolve('fin');
                log.push(f + ':' + flag);
            }}
        }}
        async function finallyOverride() {{
            try {{
                const v = await Promise.resolve(1);
                return v;
            }} finally {{
                return await Promise.resolve(99);
            }}
        }}
        const log = [];
        Promise.all([
            catchReject(1),
            catchReject(2),
            uncaughtReject(7).then((v) => 'ok:' + v, (e) => 'rej:' + e),
            tryReturnFinally(1, log),
            tryReturnFinally(2, log),
            tryReturnFinally(3, log),
            finallyOverride(),
        ]).then((r) => {{
            print(r.join('|'));
            print(log.join(','));
        }});
        "
    );
    let want = "caught:err:1|caught:err:2|rej:fail:7|11|handled:boom|12|99\nbody:10,body:10,catch:boom,body:10,fin:1,fin:2,fin:3";
    assert_async_matches_t0("rejected await + try/catch/finally", &src, want, true);
}

#[test]
fn deep_async_ping_pong_bounded_stack() {
    guarded(8, || {
        let src = format!(
            "{PAST_THE_WINDOW}
            async function ping(n, acc) {{
                if (n <= 0) return acc;
                const v = await Promise.resolve(acc + 1);
                return pong(n - 1, v);
            }}
            async function pong(n, acc) {{
                if (n <= 0) return acc;
                const v = await Promise.resolve(acc + 2);
                return ping(n - 1, v);
            }}
            async function loopAwaits(n) {{
                let s = 0;
                for (let i = 0; i < n; i++) {{
                    s = await Promise.resolve(s + 1);
                }}
                return s;
            }}
            Promise.all([ping(1200, 0), loopAwaits(1200)]).then((r) => print(r.join(',')));
            "
        );
        // 600 ping steps (+1) + 600 pong steps (+2) = 1800.
        assert_async_matches_t0("deep async ping-pong 1200", &src, "1800,1200", false);
    });
}

#[test]
fn sampled_tier_warms_up_and_resumes_async_in_t1() {
    let _g = report_lock();
    // Warm up inside an async function loop so T1 compiles on LoopPoll while running in T0,
    // then suspends at `await` and resumes into T1 via `call::run_resumed`.
    // Keep the inner loop small (30) so each single T0 resume stays well within the debug
    // `Dispatch::Sibling` stack bound while `outer = 1000` crosses the 10_000 budget poll 3 times:
    // the first sample of a function decides nothing (`ep9_tier/src/choose.rs`).
    let src = "
        async function warmAsync(outer, inner) {
            let total = 0;
            for (let k = 0; k < outer; k++) {
                let s = 0;
                for (let i = 0; i < inner; i++) {
                    s = (s + i) | 0;
                }
                const v = await Promise.resolve(s & 255);
                total += v;
            }
            return total;
        }
        warmAsync(1000, 30).then((r) => print(r));
    ";
    let t0 = run_script(Dispatch::Match, None, false, src);
    assert!(t0.is_ok(), "T0: {t0:?}");

    let dispatches: &[Dispatch] = if cfg!(unix) {
        &[Dispatch::Match, Dispatch::Sibling]
    } else {
        &[Dispatch::Match]
    };
    for &dispatch in dispatches {
        let before = report().compiled;
        let got = run_script(dispatch, Some(SAMPLED), false, src);
        let after = report().compiled;
        assert_eq!(got, t0, "sampled {dispatch:?}");
        assert!(
            after > before,
            "sampled {dispatch:?}: expected hot async function to compile ({before} -> {after})"
        );
    }
}

#[test]
fn es_module_sync_and_top_level_await_under_force_tier() {
    let _g = report_lock();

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
            if map.contains_key(spec) {
                Ok(spec.to_string())
            } else {
                Err(format!("unknown module {spec}"))
            }
        };
        let mut load = |name: &str| -> Result<ep9_bytecode::VerifiedUnit, CompileFailure> {
            let src = map
                .get(name)
                .ok_or_else(|| CompileFailure::Syntax(format!("missing module {name}")))?;
            ep9_frontend::compile_module(src).map_err(|e| CompileFailure::Syntax(format!("{e:?}")))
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

    // 1. Sync ES module (`MODE_SYNC`, live bindings, hoisted function, exports/imports).
    let sync_modules = [
        (
            "dep.mjs",
            "export let counter = 10;
             export function inc(d) { counter += d; return counter; }
             inc(5);",
        ),
        (
            "main.mjs",
            "import { counter, inc } from 'dep.mjs';
             let sum = counter;
             for (let i = 1; i <= 4; i++) sum += inc(i);
             print('sync-mod:' + sum + ':' + counter);",
        ),
    ];

    // 2. Top-level `await` ES module (`MODE_ASYNC_FUNCTION`, child TLA dep + parent TLA +
    //    caught rejected top-level await).
    let tla_modules = [
        (
            "async_dep.mjs",
            "const a = await Promise.resolve(20);
             const b = await Promise.resolve(22);
             export const value = a + b;
             export async function addTo(x) { return (await Promise.resolve(x)) + value; }",
        ),
        (
            "tla_main.mjs",
            "import { value, addTo } from 'async_dep.mjs';
             let caught = 'none';
             try {
                 await Promise.reject('tla-err');
             } catch (e) {
                 caught = e;
             }
             const total = await addTo(8);
             print('tla-mod:' + value + ':' + total + ':' + caught);",
        ),
    ];

    for (name, entry, mods, want) in [
        (
            "sync ES module",
            "main.mjs",
            &sync_modules[..],
            "sync-mod:95:25",
        ),
        (
            "top-level await ES module",
            "tla_main.mjs",
            &tla_modules[..],
            "tla-mod:42:50:tla-err",
        ),
    ] {
        let t0 = run_mod_graph(Dispatch::Match, None, false, entry, mods);
        assert_eq!(t0, Ok(want.to_string()), "{name}: T0");

        let mut configs = vec![
            ("Form N (Match)", Dispatch::Match, false),
            ("Form N (GC)", Dispatch::Match, true),
        ];
        if cfg!(unix) {
            configs.push(("Form T (Sibling)", Dispatch::Sibling, false));
            configs.push(("Form T (Sibling GC)", Dispatch::Sibling, true));
        }

        for (label, dispatch, gc_stress) in configs {
            let before = report().compiled;
            let got = run_mod_graph(dispatch, Some(FORCE), gc_stress, entry, mods);
            let after = report().compiled;
            assert_eq!(got, t0, "{name} [{label}]");
            assert!(
                after > before,
                "{name} [{label}]: expected module function 0 to compile ({before} -> {after})"
            );
        }
    }
}

#[test]
fn async_switch_e2e_program_matches_t0() {
    let src = include_str!("e2e/async/async-switch.js");
    let want = include_str!("e2e/async/async-switch.out").trim_end();
    assert_async_matches_t0("e2e async-switch.js", src, want, true);
}
