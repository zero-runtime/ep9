//! The entry at a loop header (`ep9_baseline` `templates/loop_entry.rs`, `ep9_vm` `tier::loop_entry`): a T0
//! frame that loops goes on in the T1 code of its function. Each program runs in T0, with the sampled tier and
//! with the forced one, and gives the same text; the count of the entries says that a loop really went over.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

use std::sync::{Mutex, MutexGuard, Once, PoisonError};

use ep9_tier::{Permit, TierFlags, detail_lines, exec_options_for, set_permit};
use ep9_vm::{Dispatch, ExecOptions, Isolate, IsolateConfig, Local, Preset};

const FORCED: TierFlags = TierFlags {
    t1: false,
    force: true,
    ..TierFlags::OFF
};
const SAMPLED: TierFlags = TierFlags {
    t1: true,
    force: false,
    ..TierFlags::OFF
};

/// The counts are of the process.
static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    let _ = set_permit(Permit::BUILD);
    let lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    // The first code of the process tests the unwinder for good, and that walk gives up after 65,536 native frames.
    // With no optimization a loop in T0 has more, so a small function goes first.
    static FIRST: Once = Once::new();
    FIRST.call_once(|| {
        let src = "function f() { return 1; } f();";
        let got = run(FORCED, Dispatch::Sibling, src, false);
        assert_eq!(got.as_deref(), Ok("1"));
    });
    lock
}

/// The frames that went over so far.
fn entered() -> u64 {
    let lines = detail_lines();
    let line = lines.iter().find(|l| l.starts_with("t1 loops=")).unwrap();
    line.rsplit('=').next().unwrap().parse().unwrap()
}

/// `f` on a large native stack: with no optimization each instruction that T0 runs takes some of it.
fn on_a_large_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let thread = std::thread::Builder::new().stack_size(4 << 30);
    match thread.spawn(f).expect("a thread").join() {
        Ok(t) => t,
        Err(p) => std::panic::resume_unwind(p),
    }
}

/// The text of the completion value of the script `src`, or the message of the uncaught exception.
fn run(flags: TierFlags, dispatch: Dispatch, src: &str, stress: bool) -> Result<String, String> {
    let exec = match flags.on() {
        false => ExecOptions::jit(),
        true => exec_options_for(Preset::JIT, flags, dispatch).expect("T1 in this build"),
    };
    let mut config = IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    if stress {
        config.heap.gc_stress = 16;
        config.heap.verify_after_gc = true;
    }
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    // The native stack that is in use, in units of 16 bytes.
    iso.register_host_function("depth", 0, |_, _, _, _| {
        let here = 0u8;
        let at = std::hint::black_box(&raw const here).addr();
        Ok(Local::int32((at >> 4) as i32))
    });
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let out = iso.with_cx(|cx| {
        let v = cx.run_script(unit, "loop.js")?;
        Ok(cx.display(v))
    });
    out.map_err(|e| e.message)
}

/// Each loop runs 25,000 passes or more: 2 polls and some, so the sampled tier asks in the loop. The last part:
/// its choice is clear, so the loop has to go over. (The others are steps for the most part, and the choice may
/// leave them in T0.)
const PROGRAMS: &[(&str, &str, bool)] = &[
    ("a counter", "function f(n) { let s = 0; for (let i = 0; i < n; i++) s = (s + i * 3) | 0; return s; } f(45000);", true),
    ("the header at offset 0", "function f(n) { while (n-- > 0); return n; } f(45000);", true),
    ("doubles", "function f(n) { let x = 0.5; for (let i = 0; i < n; i++) { x = x * 0.75 + i; } return x; } f(45000);", true),
    ("a try block around the body, a throw at some passes",
     "function f(n) { let s = 0, c = 0; for (let i = 0; i < n; i++) { try { if (i % 9000 === 8999) throw i; s = (s + i) | 0; } catch (e) { c += e; } finally { s ^= 1; } } return s + ',' + c; } f(45000);", true),
    ("a try block around the loop, a throw behind the entry",
     "function f(n) { let s = 0; try { for (let i = 0; ; i++) { if (i === n) throw 'end ' + i; s = (s + i) | 0; } } catch (e) { return e + s; } } f(45000);", true),
    ("a switch in the loop",
     "function f(n) { let s = 0; for (let i = 0; i < n; i++) { switch (i & 7) { case 0: s += 1; break; case 1: s += i; break; case 2: s ^= i; case 3: s -= 2; break; case 4: continue; default: s = (s + 3) | 0; } s |= 0; } return s; } f(45000);", true),
    ("nested loops, continue to the outer one",
     "function f(n) { let s = 0; outer: for (let i = 0; i < n; i++) { for (let j = 0; j < 9; j++) { if (j === 7) continue outer; if (j === 3 && (i & 1)) continue; s = (s + j * i) | 0; } s = -1; } return s; } f(7000);", true),
    ("an inner loop that runs long, 3 times",
     "function f(n) { let s = 0; for (let i = 0; i < 3; i++) { for (let j = 0; j < n; j++) s = (s + j) | 0; s = s ^ i; } return s; } f(15000);", true),
    ("do and while", "function f(n) { let i = 0, s = 0; do { i++; while (i % 5) { i++; s += 2; } } while (i < n); return s + i; } f(60000);", true),
    ("the receiver", "const o = { x: 1, y: 2, m(n) { for (let i = 0; i < n; i++) { this.x = (this.x + this.y) | 0; } return this.x; } }; o.m(45000);", true),
    ("a receiver that is no cell",
     "Number.prototype.k = 3; Object.defineProperty(Number.prototype, 'who', { get() { 'use strict'; return typeof this; } });
      function f(n) { 'use strict'; let s = 0; for (let i = 0; i < n; i++) { s = (s + this.k) | 0; } return s + this.who; } f.call(7, 45000) + f.call({ k: 1, who: 2 }, 45000);", false),
    ("the contexts outside",
     "function mk() { let a = 1, b = 2; return () => { let c = 3; return () => { let s = 0; for (let i = 0; i < 45000; i++) { a = (a + b) | 0; c = (c + a) | 0; s = (s ^ c) | 0; } return [a, b, c, s].join(); }; }; } mk()()();", true),
    ("a context for each pass",
     "function f(n) { const fs = []; let s = 0; for (let i = 0; i < n; i++) { let x = i; const g = () => (x += i); if (i % 4000 === 0) fs.push(g); s = (s + g()) | 0; } return s + ',' + fs.map((g) => g()).join(); } f(30000);", true),
    ("arguments and rest", "function f(n, ...r) { let s = 0; for (let i = 0; i < n; i++) { s = (s + r[i & 1] + arguments[2]) | 0; s = (s ^ (i << 2) ^ (i >> 3)) & 65535; } return s + r.length + arguments.length; } f(45000, 5, 6);", true),
    ("calls and a construct", "class P { constructor(x) { this.x = x; } get y() { return this.x + 1; } } function g(a, b) { return (a ^ b) | 0; } function f(n) { let s = 0; for (let i = 0; i < n; i++) { s = g(s, new P(i).y); } return s; } f(30000);", false),
    ("for-of, for-in, a break that closes",
     "let closed = 0; const it = { [Symbol.iterator]() { let i = 0; return { next() { return { done: false, value: i++ }; }, return() { closed++; return {}; } }; } };
      function f(n) { let s = 0; for (const v of it) { if (v > n) break; s = (s + v) | 0; } for (let i = 0; i < 9000; i++) for (const k in { a: 1, b: 2 }) s += k.length; return s; } f(30000) + ',' + closed;", false),
    ("strings", "function f(n) { let t = '', h = 0; for (let i = 0; i < n; i++) { t += i & 7; if (t.length > 90) t = ''; h = (h * 31 + (t.charCodeAt(i % 90) | 0)) | 0; } return h + t; } f(30000);", false),
    ("a generator with a loop in it", "function* g(n) { let s = 0; for (let i = 0; i < n; i++) { s = (s + i) | 0; if (i % 15000 === 14999) { const r = yield s; s += r; } } return s; } const it = g(45000); let out = ''; for (let r, k = 1; !(r = it.next(k++)).done;) out += r.value + ','; out;", true),
    ("the script itself", "var s = 0; for (var i = 0; i < 45000; i++) { s = (s + i) | 0; } s + ',' + i;", true),
    ("the script itself, let and a closure", "let s = 0; for (let i = 0; i < 30000; i++) { const g = () => i; s = (s + g()) | 0; } s;", true),
    ("the stack of an error",
     "function deep(i) { if (i === 29999) { return new Error('at ' + i).stack; } }
      function f(n) { let t;
        for (let i = 0; i < n; i++) {
          const u = deep(i);
          if (u) t = u;
        }
        return t; }
      f(30000) + f(30001);", true),
    ("an uncaught throw", "function f(n) { for (let i = 0; ; i++) { if (i > n) null.x; } } f(45000);", true),
    ("a function that calls itself in its loop", "function f(n, d) { let s = d; for (let i = 0; i < n; i++) { s = (s + i) | 0; if (d && i === n - 2) s = (s + f(n, d - 1)) | 0; } return s; } f(15000, 2);", true),
    ("a loop that changes what it reads", "function f(n) { let o = { v: 1 }; let s = 0; for (let i = 0; i < n; i++) { if (i === 25000) o = { w: 1, v: 2.5 }; if (i === 35000) o = Object.create({ v: '3' }); s += o.v * 1; } return s; } f(45000);", true),
];

/// 200 locals, and a body that is longer than 1 byte (or 2) can say: the prefixed forms of `JumpLoop`.
fn wide(body: usize) -> String {
    let locals: String = (0..200).map(|i| format!("let v{i} = {i};")).collect();
    let sum: String = (0..body)
        .map(|i| format!("v{} = (v{} + i) | 0;", i % 200, (i + 7) % 200))
        .collect();
    format!(
        "function f(n) {{ {locals} let i = 0; while (i < n) {{ i++; if (i % 64) continue; {sum} }} return v3 + v190; }} f(45000);"
    )
}

/// `src` gives the text of T0 with both tiers, and with `goes` its loop went over in the sampled one.
fn same(name: &str, src: &str, goes: bool, stress: bool) {
    let want = run(TierFlags::OFF, Dispatch::Sibling, src, false);
    assert_eq!(
        want.is_err(),
        name == "an uncaught throw",
        "{name}: {want:?}"
    );
    for (tier, flags) in [("forced", FORCED), ("sampled", SAMPLED)] {
        let before = entered();
        let got = run(flags, Dispatch::Sibling, src, stress);
        assert_eq!(got, want, "{name}, {tier}, GC stress {stress}");
        // A forced function has its code from its first call on (`a_frame_that_left_comes_back`).
        let n = entered() - before;
        assert!(
            n > 0 || flags.force || !goes,
            "{name}, {tier}: no loop went over"
        );
    }
}

#[test]
fn a_loop_goes_over_and_gives_the_result_of_t0() {
    let _l = lock();
    on_a_large_stack(|| {
        for &(name, src, goes) in PROGRAMS {
            same(name, src, goes, false);
        }
    });
}

#[test]
fn a_loop_with_a_prefixed_jump_goes_over() {
    let _l = lock();
    on_a_large_stack(|| {
        same("Wide", &wide(40), true, false);
    });
}

/// True if the handlers of T0 jump to the next one. With no optimization of `ep9_vm` each one calls it, and a loop
/// takes more native stack in each pass.
fn handlers_jump() -> bool {
    let src = "function f() { const a = depth(); for (let i = 0; i < 1000; i++); return Math.abs(a - depth()); } f();";
    let grows = run(TierFlags::OFF, Dispatch::Sibling, src, false).expect("no throw");
    grows.parse::<u32>().expect("an int32") < 1000
}

#[test]
fn a_loop_goes_over_under_gc_stress() {
    let _l = lock();
    on_a_large_stack(|| {
        // Each GC scans the whole native stack: with 1 for each 16 cells the test has no end then (15 minutes).
        let jump = handlers_jump();
        assert!(jump || cfg!(debug_assertions), "the handlers of T0 call");
        if !jump {
            eprintln!("not run: a build with no optimization");
            return;
        }
        for &(name, src, goes) in PROGRAMS {
            if [
                "a context for each pass",
                "strings",
                "calls and a construct",
            ]
            .contains(&name)
            {
                same(name, src, goes, true);
            }
        }
    });
}

/// Under the match loop the code has form N, and it has no entry: the loop stays in T0.
#[test]
fn the_match_loop_stays_in_t0() {
    let _l = lock();
    on_a_large_stack(|| {
        for (name, src, _) in PROGRAMS {
            let want = run(TierFlags::OFF, Dispatch::Match, src, false);
            for flags in [FORCED, SAMPLED] {
                let before = entered();
                assert_eq!(run(flags, Dispatch::Match, src, false), want, "{name}");
                assert_eq!(entered(), before, "{name}");
            }
        }
    });
}

/// The forced tier: a throw goes on in T0, at the handler of the frame, and the loop comes back at the next poll.
#[test]
fn a_frame_that_left_comes_back() {
    let _l = lock();
    on_a_large_stack(|| {
        let src = "function f(n) {
                       let s = 0;
                       for (let i = 0; i < n; i++) { try { if (i % 15000 === 14999) throw i; s = (s + i) | 0; } catch (e) { s ^= e; } }
                       return s;
                   } f(60000);";
        let want = run(TierFlags::OFF, Dispatch::Sibling, src, false);
        assert!(want.is_ok(), "{want:?}");
        let before = entered();
        assert_eq!(run(FORCED, Dispatch::Sibling, src, false), want);
        // 4 throws; no poll comes after the last one.
        assert_eq!(entered() - before, 3);
    });
}

/// Strict code with a number as its receiver. Its text takes no receiver for a cell (`object_receiver` of
/// `ep9_baseline`), so nothing holds its frame back but the choice: the access leaves no record, and with nothing
/// else in the loop it does not pay. (What the text of a loop does need: `ep9_tier` `t1/tests/loop_needs.rs`.)
#[test]
fn a_loop_with_a_number_as_the_receiver_goes_over_if_it_pays() {
    let _l = lock();
    on_a_large_stack(|| {
        let more = "s = (s ^ (i << 3) ^ (i >> 2)) & 65535; s = (s + (i & 15) * 3) | 0;";
        for (receiver, more, goes) in [("7", "", false), ("7", more, true), ("{ k: 1 }", "", true)]
        {
            let src = format!(
                "Number.prototype.k = 3;
                 function f(n) {{
                     'use strict';
                     let s = this.k;
                     for (let i = 0; i < n; i++) {{ s = (s + this.k) | 0; {more} }}
                     return s;
                 }}
                 f.call({receiver}, 45000) + f.call(5, 10) + f.call({{ k: 4 }}, 10);"
            );
            let want = run(TierFlags::OFF, Dispatch::Sibling, &src, false);
            assert!(want.is_ok(), "{want:?}");
            let before = entered();
            assert_eq!(run(SAMPLED, Dispatch::Sibling, &src, false), want);
            assert_eq!(entered() > before, goes, "{receiver} {more}");
        }
    });
}
