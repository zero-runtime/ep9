//! T2 code in an isolate (`ep9_tier` `t2.rs`): each program runs in T0, with the sampled tier and with the forced
//! one, in both forms of the code, and gives the same text. The counts say that T2 code ran and left.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

use std::sync::{Mutex, MutexGuard, Once, PoisonError};

use ep9_tier::{
    OptTests, Permit, TierFlags, detail_lines, exec_options_for, opt_counts, set_opt_tests,
    set_permit,
};
use ep9_vm::{Dispatch, ExecOptions, Isolate, IsolateConfig, Preset};

const FORCED: TierFlags = TierFlags {
    force: true,
    opt: true,
    ..TierFlags::OFF
};
const SAMPLED: TierFlags = TierFlags {
    t1: true,
    opt: true,
    ..TierFlags::OFF
};

/// The counts are of the process.
static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    let _ = set_permit(Permit::BUILD);
    let lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    // As in `t1_loop_entry.rs`: the first code of the process tests the unwinder.
    static FIRST: Once = Once::new();
    FIRST.call_once(|| {
        let src = "function f() { return 1; } f(); f(); f(); f();";
        let got = run(FORCED, Dispatch::Sibling, src, 0);
        assert_eq!(got.as_deref(), Ok("1"));
    });
    lock
}

/// `f` on a large native stack: with no optimization each instruction that T0 runs takes some of it.
fn on_a_large_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let thread = std::thread::Builder::new().stack_size(4 << 30);
    match thread.spawn(f).expect("a thread").join() {
        Ok(t) => t,
        Err(p) => std::panic::resume_unwind(p),
    }
}

/// The text of the completion value of the script `src`, or the message of the uncaught exception. `stress`: a
/// collection before every n-th allocation.
fn run(flags: TierFlags, dispatch: Dispatch, src: &str, stress: u32) -> Result<String, String> {
    let exec = match flags.on() {
        false => ExecOptions::jit(),
        true => exec_options_for(Preset::JIT, flags, dispatch).expect("T2 in this build"),
    };
    let mut config = IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    config.heap.gc_stress = stress;
    config.heap.verify_after_gc = stress != 0;
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let out = iso.with_cx(|cx| {
        let v = cx.run_script(unit, "t2.js")?;
        Ok(cx.display(v))
    });
    out.map_err(|e| e.message)
}

/// The one hot function of the first connection: T0 to T1 to T2, a return, and a check that fails.
#[test]
fn a_loop_of_numbers_goes_up_and_comes_back() {
    let _lock = lock();
    let src = "function f(n) { let s = 0;
          for (let i = 0; i < n; i++) for (let j = 0; j < 8; j++) for (let k = 0; k < 8; k++) s = (s + i * j + k) | 0;
          return s; }
        let t = 0; for (let k = 0; k < 2000; k++) t = (t + f(8 + (k & 3))) | 0;
        const wide = f(3.5) + ',' + f('7') + ',' + f({ valueOf() { return 9; } });
        for (let k = 0; k < 2000; k++) t = (t + f(8 + (k & 3))) | 0;
        t + ',' + wide;";
    let want = on_a_large_stack(move || run(TierFlags::OFF, Dispatch::Match, src, 0));
    for flags in [FORCED, SAMPLED] {
        for dispatch in [Dispatch::Match, Dispatch::Sibling] {
            let before = opt_counts();
            let got = on_a_large_stack(move || run(flags, dispatch, src, 0));
            assert_eq!(got, want, "{flags:?}, {dispatch:?}");
            let after = opt_counts();
            assert!(
                after.0 > before.0 && after.1 > before.1,
                "{flags:?}, {dispatch:?}: {before:?} to {after:?}, {:#?}",
                detail_lines()
            );
        }
    }
}

/// Programs with one shape each of what T2 has typed code for. `run(n)` is hot; the text is its results.
const PROGRAMS: [(&str, &str); 10] = [
    (
        "numbers and arrays",
        "function run(n) { const a = [], b = [0.5]; let s = 0, d = 1.25;
           for (let i = 0; i < n; i++) { a[i] = i * 3 & 15; b[i] = d; d = d * 1.5 % 7; }
           for (let i = 0; i < n; i++) { s = s + a[i] | 0; d += b[i]; if (a[i] > 12) s ^= i; }
           return s + d; }",
    ),
    (
        "fields",
        "class V { constructor(x, y) { this.x = x; this.y = y; } get sum() { return this.x + this.y; }
           set both(v) { this.x = v; this.y = v; } scale(k) { this.x *= k; this.y *= k; return this; } }
         function run(n) { const v = new V(1, 2.5); let s = 0;
           for (let i = 0; i < n; i++) { v.scale(i & 1 ? 2 : 0.5); s += v.sum; if (i % 5 === 4) v.both = i; }
           return s; }",
    ),
    (
        "methods of 3 shapes",
        "class A { a(x) { return x + 1; } } class B { constructor() { this.k = 2; } a(x) { return x * this.k; } }
         class C extends B { a(x) { return x - this.k; } }
         const all = [new A, new B, new C];
         function run(n) { let s = 0; for (let i = 0; i < n; i++) s = all[i % 3].a(s) & 1023; return s; }",
    ),
    (
        "globals and closures",
        "var g = 1; let l = 2; const add = (() => { let count = 0; return (x) => { count += x; return count; }; })();
         function step(x) { g = g + x & 255; l = g ^ l; return g; }
         function run(n) { let s = 0; for (let i = 0; i < n; i++) s += step(i) + add(1); return s + ',' + g + ',' + l; }",
    ),
    (
        "Math",
        "function run(n) { let s = 0; for (let i = 1; i <= n; i++)
           s += Math.floor(i / 3) + Math.sqrt(i) + Math.max(i, 5) - Math.abs(-i) + Math.imul(i, i) % 3 + Math.min(i, s) * 0;
           return s; }",
    ),
    (
        "a throw in a loop",
        "function bad(x) { if (x % 7 === 6) throw new Error('at ' + x); return x; }
         function run(n) { let s = ''; let k = 0; for (let i = 0; i < n; i++) { try { k += bad(i); } catch (e) { s += e.message + ';'; } }
           return s + k; }",
    ),
    (
        "objects that grow",
        "function run(n) { let last = null, s = 0;
           for (let i = 0; i < n; i++) { const o = {}; o.a = i; o.b = last; o.c = i * 0.5; o.d = 'x'; if (i & 1) o.e = o; last = i % 4 ? o : null; s += o.c; }
           return s + (last ? Object.keys(last).join('') : ''); }",
    ),
    (
        "calls and constructs",
        "function P(x, y) { this.x = x; this.y = y; } class Q { v = 1; constructor(x) { this.x = x; } } class R extends Q { constructor(x, y) { super(x); this.y = y; } } class S extends Q { constructor(x) { super(x); try { super(x + 1); } catch (e) { this.w = x; } } }
         function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
         function many(a, b, c, d, e) { let s = 0; for (let i = 0; i < 2; i++) s += (a | 0) + (e === undefined ? 0.5 : e); return s + (d | 0); }
         function run(n) { let s = 0, k = 1.5;
           for (let i = 0; i < n; i++) { const p = new P(i, k), q = new Q(i), r = new R(i, p); s += new S(i).w + p.y + q.v + r.y.x + r.x; k = k * 1.25 % 9; s += many(i, s, k) + many(i, 1, 2, 3, k) + many(...[i, 2]); if (i & 1) s += fib(i & 7); }
           return s; }",
    ),
    (
        "calls that throw and calls of other things",
        "const bound = function (x) { return this.k + x; }.bind({ k: 3 }); const px = new Proxy(function (x) { return x + 1; }, {});
         function* gen(n) { for (let i = 0; i < n; i++) yield i; } function no(x) { if (x > 7) null.x; return x; } class K { constructor() { if (new.target !== K) throw 'k'; this.t = 1; } }
         function run(n) { let s = 0, k = 0.5; const o = { m(x) { return this.w + x; }, w: 2, get g() { return no(this.w); } };
           for (let i = 0; i < n; i++) { k += i; try { s += bound(i) + px(i) + o.m(i) + o.g + no(i) + new K().t; } catch (e) { s += k; } for (const j of gen(3)) s += j; s += Math.hypot(i, 3) + [3, 1, 2].sort((a, b) => a - b)[0]; }
           return s; }",
    ),
    (
        "strings and undefined",
        "function run(n) { let s = 0, t = 'abc', u; for (let i = 0; i < n; i++) { s += t.length; if (u === undefined) u = i; else if (typeof u === 'number' && i > 5) u = undefined;
             if (s > 40) { t = t + 'd'; s = 0; } if (t.length > 20) t = ''; } return s + t + String(u); }",
    ),
];

/// The script of a program: hot, then with other sizes, then hot again.
fn hot(program: &str) -> String {
    format!(
        "{program}
         const out = []; for (let i = 0; i < 12; i++) out.push(run(9)); for (let i = 0; i < 4; i++) out.push(run(i * 11));
         for (let i = 0; i < 6; i++) out.push(run(10)); out.push(run(150)); out.join('|');"
    )
}

/// Each program with the guard k of each code as one that always fails, for each k up to 47, and with a bad
/// Value in what is dead.
#[test]
fn each_check_can_fail() {
    let _lock = lock();
    let step = if cfg!(debug_assertions) { 5 } else { 1 };
    on_a_large_stack(move || {
        for (name, program) in PROGRAMS {
            let src = hot(program);
            let want = run(TierFlags::OFF, Dispatch::Match, &src, 0);
            assert!(want.is_ok(), "{name}: {want:?}");
            for k in (0u32..48).step_by(step) {
                let dispatch = [Dispatch::Sibling, Dispatch::Match][k as usize / step % 2];
                set_opt_tests(OptTests {
                    fail: Some(k),
                    poison: true,
                    ..OptTests::default()
                });
                let got = run(FORCED, dispatch, &src, 0);
                set_opt_tests(OptTests::default());
                assert_eq!(got, want, "{name}, guard {k}, {dispatch:?}");
            }
        }
    });
}

/// The same with a leave to T0 at an instruction, another one in each code.
#[test]
fn each_instruction_can_leave() {
    let _lock = lock();
    on_a_large_stack(|| {
        for (name, program) in PROGRAMS {
            let src = hot(program);
            let want = run(TierFlags::OFF, Dispatch::Match, &src, 0);
            for dispatch in [Dispatch::Sibling, Dispatch::Match] {
                set_opt_tests(OptTests {
                    leave_in_turn: true,
                    ..OptTests::default()
                });
                let got = run(FORCED, dispatch, &src, 0);
                set_opt_tests(OptTests::default());
                assert_eq!(got, want, "{name}, {dispatch:?}");
            }
        }
    });
}

/// The same with a collection at each allocation and at each 13th one. The verifier of the heap runs too.
#[test]
fn a_collection_can_come_at_each_allocation() {
    let _lock = lock();
    on_a_large_stack(|| {
        for (name, program) in PROGRAMS {
            let src = hot(program);
            let want = run(TierFlags::OFF, Dispatch::Match, &src, 0);
            for (dispatch, stress) in [
                (Dispatch::Sibling, 1),
                (Dispatch::Match, 1),
                (Dispatch::Sibling, 13),
            ] {
                let got = run(FORCED, dispatch, &src, stress);
                assert_eq!(got, want, "{name}, {dispatch:?}, stress {stress}");
            }
        }
    });
}

/// A function whose checks fail again and again keeps no T2 code (rule P4 of `t2.rs`).
#[test]
fn a_function_with_many_exits_retires() {
    let _lock = lock();
    let src = hot(PROGRAMS[1].1);
    let retired = || {
        let line = detail_lines()
            .into_iter()
            .find(|l| l.starts_with("t2 exits"));
        let n = line.and_then(|l| l.split("retired=").nth(1).map(str::to_owned));
        n.map_or(0, |n| n.parse::<u64>().expect("a count"))
    };
    let before = retired();
    on_a_large_stack(move || {
        let want = run(TierFlags::OFF, Dispatch::Match, &src, 0);
        set_opt_tests(OptTests {
            fail: Some(0),
            ..OptTests::default()
        });
        let got = run(FORCED, Dispatch::Sibling, &src, 0);
        set_opt_tests(OptTests::default());
        assert_eq!(got, want);
    });
    assert!(retired() > before, "{:#?}", detail_lines());
}

/// A check of a constant that always fails (`-0` as an int32) stands above a call and below it. Nothing keeps its
/// value over the call, so the function has code.
#[test]
fn a_check_of_a_constant_is_not_kept_over_a_call() {
    let _lock = lock();
    let src = "var t = 0; const o = { w: 1 }; function world(n) { let s = 0; for (let i = 0; i < 2; i++) s += n; return s; }
        function f(n, a) { let s = 0; for (let i = 0; i < n; i++) { for (let j = 0; j < 4; j++) { world(++t); } o.w += (-0 % a); s += o.w; } return s; }
        const out = []; for (let i = 0; i < 9; i++) out.push(f(i + 3, 46341)); out.join() + t;";
    let refused = || {
        let line = detail_lines()
            .into_iter()
            .find(|l| l.starts_with("t2 compiled"));
        line.map_or(String::new(), |l| {
            let causes = l.split("causes=").nth(1).unwrap_or("").split(' ').next();
            causes.unwrap_or("").to_owned()
        })
    };
    let before = refused();
    on_a_large_stack(move || {
        let want = run(TierFlags::OFF, Dispatch::Match, src, 0);
        for dispatch in [Dispatch::Sibling, Dispatch::Match] {
            assert_eq!(run(FORCED, dispatch, src, 0), want, "{dispatch:?}");
        }
    });
    assert_eq!(refused(), before);
}

/// Two realms with the same script: a function of one realm gets its code at a sample in a call by the other one,
/// and calls a function of that other one. The bindings that the callee reads are those of its own realm.
#[test]
fn a_function_of_another_realm_reads_its_own_bindings() {
    let _lock = lock();
    let of = |start: u32| {
        format!(
            "let own = {start}; var wide = {start}; let g;
             function leaf(a) {{ return own + a | 0; }} function leaf2(a) {{ return wide + a | 0; }}
             function hot(x, e) {{ let s = x + 1; if (e) return s; return s + g(1); }}
             function call(f, x, e) {{ const r = f(x, e); return r + 0; }}
             ({{ leaf, leaf2, hot, call, set(f) {{ g = f; }} }});"
        )
    };
    let last =
        "const o = []; for (const k of ['leaf', 'leaf2']) for (const [f, c] of [[a, b], [b, a]]) {
          a.set(c[k]); b.set(c[k]);
          for (let i = 0; i < 5; i++) o.push(c.call(f.hot, i, false));
          for (let i = 0; i < 2; i++) o.push(c.call(f.hot, 0.5, false));
          o.push(c.call(f.hot, 1, true));
          for (let i = 0; i < 5; i++) o.push(c.call(f.hot, i, false)); }
        o.join();";
    let run = move |flags: TierFlags, dispatch: Dispatch| {
        let exec = match flags.on() {
            false => ExecOptions::jit(),
            true => exec_options_for(Preset::JIT, flags, dispatch).expect("T2 in this build"),
        };
        let config = IsolateConfig {
            dispatch,
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        };
        let mut iso = Isolate::new_with(config, exec).expect("an isolate");
        let unit = |src: &str| {
            let sloppy = ep9_frontend::Strictness::Sloppy;
            ep9_frontend::compile_script_with_completion(src, sloppy).expect("the script compiles")
        };
        let out = iso.with_cx(|cx| {
            for (name, start) in [("a", 1000), ("b", 7)] {
                let realm = cx.create_realm()?;
                let made = cx.with_realm(realm, |cx| cx.run_script(unit(&of(start)), name))?;
                let global = cx.global();
                cx.set(global, name, made, true)?;
            }
            let v = cx.run_script(unit(last), "realms.js")?;
            Ok(cx.display(v))
        });
        out.map_err(|e| e.message)
    };
    on_a_large_stack(move || {
        let want = run(TierFlags::OFF, Dispatch::Match);
        assert!(
            want.as_ref().is_ok_and(|w| w.starts_with("9,10,")),
            "{want:?}"
        );
        for dispatch in [Dispatch::Sibling, Dispatch::Match] {
            assert_eq!(run(FORCED, dispatch), want, "{dispatch:?}");
        }
    });
}

/// The code for a frame in an inner loop has the blocks of the outer loop twice. `o.m()` has its body in the text
/// in one copy and is a call in the other one.
#[test]
fn a_call_with_a_body_in_one_copy_of_a_loop() {
    let _lock = lock();
    let src = "class C { m(a) { if (a > 33) return this.z; return this.y; } } let g = 1073741823;
        function f(n, o, ar, a) { let d = 1.5;
          for (let i = 0; i < n; i++) {
            for (let j = 0; j < 3; j++) { for (let k = 0; k < 3; k++) { a *= a; } }
            try { ar[i - 1] = o.m(((255 >>> ar[ar.length - 1]) | Math.fround(g)), ((d % o.y) + (o.w | o.y)), o.m()); } catch (e) { d = i; }
          }
          return a + d; }
        const o = new C(), ar = [1, 2.5, 'a', null, 5, 6, 7, 8], out = [];
        for (let r = 0; r < 12; r++) out.push(f(r + 3, o, ar, r)); out.join() + ar.join();";
    on_a_large_stack(move || {
        let want = run(TierFlags::OFF, Dispatch::Match, src, 0);
        assert!(want.is_ok(), "{want:?}");
        for dispatch in [Dispatch::Sibling, Dispatch::Match] {
            assert_eq!(run(FORCED, dispatch, src, 0), want, "{dispatch:?}");
        }
    });
}

/// A call with more arguments than a site of form T takes goes by the table.
#[test]
fn a_call_with_many_arguments() {
    let _lock = lock();
    // A function for each count: the one with all of them is too large for T2.
    let of = |n: u32| {
        let list: Vec<String> = (0..n).map(|i| format!("x + {i}")).collect();
        format!(
            "{{ const g = function (x) {{ return f({}) + 1; }}; for (let i = 0; i < 9; i++) o.push(g(i)); }}",
            list.join(",")
        )
    };
    let src = format!(
        "function f(a, b) {{ 'use strict'; let s = a * b; for (let i = 0; i < 2; i++) s += arguments[arguments.length - 1 - i];
           return s * arguments.length | 0; }}
         const o = []; {} o.join();",
        [3, 254, 255, 256, 257].map(of).concat()
    );
    on_a_large_stack(move || {
        let want = run(TierFlags::OFF, Dispatch::Match, &src, 0);
        for dispatch in [Dispatch::Sibling, Dispatch::Match] {
            assert_eq!(run(FORCED, dispatch, &src, 0), want, "{dispatch:?}");
        }
    });
}

/// One call with a loop that runs long: the frame goes from T0 and from T1 text into T2 code at the header of
/// a loop, also of an inner one.
#[test]
fn a_frame_in_a_loop_goes_up() {
    let _lock = lock();
    let src = "function once(n) { let s = 0, o = { a: 1 };
          for (let i = 0; i < n; i++) { for (let j = 0; j < 40; j++) { if (j === 30 && i % 3 === 0) continue; s = (s + i * j + o.a) | 0; } o.a = i & 7; }
          return s; }
        once(30000);";
    let want = on_a_large_stack(move || run(TierFlags::OFF, Dispatch::Match, src, 0));
    let frames = || {
        let line = detail_lines()
            .into_iter()
            .find(|l| l.starts_with("t2 loops"));
        let n = line.and_then(|l| l.split("frames=").nth(1).map(str::to_owned));
        n.map_or(0, |n| n.parse::<u64>().expect("a count"))
    };
    for flags in [FORCED, SAMPLED] {
        let before = frames();
        let got = on_a_large_stack(move || run(flags, Dispatch::Sibling, src, 0));
        assert_eq!(got, want, "{flags:?}");
        assert!(frames() > before, "{flags:?}: {:#?}", detail_lines());
    }
}
