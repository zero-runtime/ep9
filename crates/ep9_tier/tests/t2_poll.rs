//! The poll of a T2 loop that keeps the interrupt budget in a register (`ep9_opt` `pass/poll.rs`): the same number of
//! polls as in T0, and a request to end the program stops the loop at its next poll.
//!
//! ```text
//!  polls   a callback that asks again at each poll counts them: n rounds against 2 n rounds, T0 against T2
//!  exits   a check fails in the middle of the loop: the units of the rounds before it are charged, as in T0
//!  stop    another thread asks; the time until the isolate is back is the time of at most 1 budget
//! ```
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ep9_tier::{Permit, TierFlags, exec_options_for, opt_counts, set_permit};
use ep9_vm::{Dispatch, ExecOptions, InterruptHandle, Isolate, IsolateConfig, Preset};

const OPT: TierFlags = TierFlags {
    t1: true,
    opt: true,
    ..TierFlags::OFF
};

/// `f(n)` has one innermost loop of `n` rounds: no step in it, a load and a store with their checks, a store with a
/// slow arm, and a loop around it.
const LOOPS: &[&str] = &[
    "function f(n) { let s = 0; for (let i = 0; i < n; i++) s = (s + i) | 0; return s; }",
    "const a = new Uint8Array(16), b = new Uint8Array(16);
     function f(n) { for (let i = 0; i < n; i++) b[i & 15] = a[i & 7] + 1; return b[3]; }",
    "const a = [1, 2, 3, 4], b = [{}, 2.5, 3, 4];
     function f(n) { let s = 0; for (let i = 0; i < n; i++) { const v = a[i & 3]; b[i & 3] = v; s = (s + v) | 0; } return s; }",
    "const a = new Float64Array(1000);
     function f(n) { const m = a.length; for (let k = 0; k < n; k += 1000) for (let i = 0; i < m; i++) a[i] = a[i] * 0.5 + 1; return a[9]; }",
];

fn isolate(opt: bool) -> Isolate {
    let dispatch = Dispatch::Sibling;
    let config = IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    let exec = match opt {
        false => ExecOptions::jitless(),
        true => exec_options_for(Preset::JIT, OPT, dispatch).expect("T2 in this build"),
    };
    Isolate::new_with(config, exec).expect("an isolate")
}

/// The text of the last value; `Err(true)`: a request ended the program.
fn run(iso: &mut Isolate, text: &str) -> Result<String, bool> {
    let strictness = ep9_frontend::Strictness::Sloppy;
    let unit = ep9_frontend::compile_script_with_completion(text, strictness)
        .unwrap_or_else(|e| panic!("{e:?}: {text}"));
    let out = iso.with_cx(|cx| {
        let v = cx.run_script(unit, "poll.js")?;
        Ok(cx.display(v))
    });
    out.map_err(|e| e.terminated)
}

fn count(handle: InterruptHandle, polls: Arc<AtomicU64>) {
    let again = handle.clone();
    handle.request(Box::new(move || {
        polls.fetch_add(1, Ordering::Relaxed);
        count(again, polls);
    }));
}

/// The polls while `f` runs hot, then for `rounds` rounds.
fn polls(text: &str, opt: bool, rounds: u64) -> u64 {
    let mut iso = isolate(opt);
    let n = Arc::new(AtomicU64::new(0));
    count(iso.interrupt_handle(), Arc::clone(&n));
    let text = format!("{text}\nfor (let k = 0; k < 300; k++) f(1000); f({rounds}); 'ok'");
    assert_eq!(run(&mut iso, &text).as_deref(), Ok("ok"));
    n.load(Ordering::Relaxed)
}

fn on_a_thread(body: impl FnOnce() + Send + 'static) {
    let _ = set_permit(Permit::BUILD);
    let thread = std::thread::Builder::new().stack_size(4 << 30);
    if let Err(p) = thread.spawn(body).expect("a thread").join() {
        std::panic::resume_unwind(p);
    }
}

#[test]
fn a_loop_takes_the_units_of_t0() {
    on_a_thread(|| {
        for text in LOOPS {
            const N: u64 = 2_000_000;
            let t0 = polls(text, false, 2 * N) - polls(text, false, N);
            let before = opt_counts().0;
            let t2 = polls(text, true, 2 * N) - polls(text, true, N);
            assert!(opt_counts().0 > before, "no T2 code: {text}");
            assert!(t0 >= 190, "{t0} polls in T0: {text}");
            assert!(t2.abs_diff(t0) <= 4, "{t2} polls in T2, {t0} in T0: {text}");
        }
    });
}

#[test]
fn a_request_to_end_stops_the_loop() {
    on_a_thread(|| {
        for text in LOOPS {
            let before = opt_counts().0;
            // The machine may be busy: one quick end of 8 says that the loop looks.
            let mut best = Duration::MAX;
            for _ in 0..8 {
                let mut iso = isolate(true);
                let end = iso.terminate_handle();
                let (at, when) = mpsc::channel();
                let other = std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(60));
                    at.send(Instant::now()).expect("the isolate waits");
                    end.terminate();
                });
                let text = format!("{text}\nfor (;;) f(2000000000);");
                assert_eq!(run(&mut iso, &text), Err(true), "{text}");
                let back = Instant::now();
                best = best.min(back - when.recv().expect("the time"));
                other.join().expect("the other thread");
            }
            assert!(opt_counts().0 > before, "no T2 code: {text}");
            println!("{best:?}: {}", text.lines().last().unwrap_or(""));
            let most = if cfg!(debug_assertions) { 50 } else { 1 };
            assert!(best < Duration::from_millis(most), "{best:?}: {text}");
        }
    });
}

/// Each `f` leaves its loop at a failed check after thousands of rounds, in front of an effect and behind one, by
/// `break` and by `return`.
const WAYS: &[&str] = &[
    "function f(a, n) { let s = 0; for (let i = 0; i < n; i++) s = (s + a[i]) | 0; return s; }",
    "function f(a, n) { const b = U; for (let i = 0; i < n; i++) { b[i & 7] = i; b[9] = a[i]; } return b[9]; }",
    "function f(a, n) { let i = 0; for (; i < n; i++) if (a[i] === 7) break; return i; }",
    "function f(a, n) { for (let i = 0; i < n; i++) if (a[i] === 7) return i; return -1; }",
];

/// The polls of 80 functions like `text`: each gets hot, then meets a 7 and two times a value that is no int32.
fn polls_with_exits(text: &str, opt: bool) -> u64 {
    let mut iso = isolate(opt);
    let n = Arc::new(AtomicU64::new(0));
    count(iso.interrupt_handle(), Arc::clone(&n));
    let copies = format!("made.push({text});\n").repeat(80);
    let text = format!(
        "const U = new Int32Array(16), good = new Array(9001).fill(1);
         good[9000] = 'x'; // The arrays have one kind, so the check of the array holds and that of a value fails.
         const odd = good.slice(), seven = good.slice();
         odd[8500] = 'x'; seven[8700] = 7;
         const made = [];
         {copies}
         for (const f of made) {{
             for (let k = 0; k < 60; k++) f(good, 1000);
             for (let k = 0; k < 3; k++) f(good, 9000);
             f(seven, 9000); f(odd, 9000); f(odd, 9000);
         }}
         'ok'"
    );
    assert_eq!(run(&mut iso, &text).as_deref(), Ok("ok"));
    n.load(Ordering::Relaxed)
}

#[test]
fn a_way_out_gives_the_units_back() {
    on_a_thread(|| {
        for text in WAYS {
            let t0 = polls_with_exits(text, false);
            let before = opt_counts();
            let t2 = polls_with_exits(text, true);
            let after = opt_counts();
            println!("{t0} polls in T0, {t2} in T2, codes and exits {before:?} {after:?}: {text}");
            assert!(after.0 >= before.0 + 80, "no T2 code: {text}");
            assert!(after.1 >= before.1 + 80, "no exits: {text}");
            assert!(t2.abs_diff(t0) <= 4, "{t2} polls in T2, {t0} in T0: {text}");
        }
    });
}
