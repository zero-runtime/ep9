//! The direct call and the direct return between form T texts (T1 S6 head 3) keep the native
//! record of the span as it is. So the native stack must be the same on each way into such a
//! callee and out of it, also when a frame of T0, a throw or a construct is between.
//!
//! | Test | It shows |
//! |---|---|
//! | `each_way_through_form_t_code_keeps_the_native_stack` | the native stack pointer that a host function sees does not move over 900 rounds (3 budget polls) of a program whose calls go each way: direct, through `call_push`, a construct with each kind of result, a throw to a handler 1 and 2 frames up, a callee in T0, a callee that leaves for T0 in the middle. The host function itself has [`WAYS_IN`] ways in, each with its own constant depth |
//! | `the_stack_check_finds_a_leak` | the check of that test fails for a leak of 16 bytes at each round, at each poll, and once |
//! | `a_native_walk_passes_direct_callees` | the system unwinder, started 5 direct calls deep, finds 1 frame of T1 text and then the Rust frames of the thread: the direct calls add no native frame, and the unwind rows hold behind a direct entry and behind a resume pad (not shown on macOS: its walk needs the unwind entry of the text, but it passes without the rows) |
//! | `a_leave_in_a_direct_callee` | a leave for T0 at each offset of 1 callee, between 2 T1 frames: the results are those of T0 |
//!
//! That the calls are direct ones is a count of the VM: the tests check it only in a build with
//! `--features ep9_vm/tier-stats`. In every other build they also pass when each call takes the
//! way through `call_push`.
//!
//! Every test body runs on a worker thread with a time guard of 120 s. Windows makes form N, which
//! has no such call.
#![cfg(all(
    feature = "jit",
    unix,
    any(target_arch = "aarch64", target_arch = "x86_64")
))]

#[allow(dead_code)]
#[path = "common/t1.rs"]
mod t1;

use std::cell::RefCell;
use std::sync::{Mutex, PoisonError};

use ep9_baseline::Control;
use ep9_vm::{Args, Cx, Dispatch, Isolate, JsResult, Local};
use t1::{Plan, isolate_with, plan, seen, t0_isolate};

fn guarded<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel();
    let h = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(120)) {
        Ok(v) => v,
        Err(RecvTimeoutError::Timeout) => panic!("time guard: no result after 120 s"),
        Err(RecvTimeoutError::Disconnected) => match h.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!("the worker sends before it ends"),
        },
    }
}

thread_local! {
    /// The native stack addresses that `sp` saw.
    static STACK: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    /// The return addresses of each `walk`.
    static WALKS: RefCell<Vec<Vec<usize>>> = const { RefCell::new(Vec::new()) };
}

/// The most frames that a walk takes. In a plain debug build the T0 handlers nest, and a walk
/// passes about 700 frames. With wrong unwind info a walk may have no end.
const MAX_FRAMES: usize = 10_000;

/// `sp()`: notes the address of a local of this function.
#[inline(never)]
fn sp<'s>(_: &mut Cx<'s>, this: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let here = 0u64;
    let at = std::hint::black_box(&raw const here).addr();
    STACK.with(|s| s.borrow_mut().push(at));
    Ok(this)
}

/// `walk(x)`: notes the native return addresses; x.
#[inline(never)]
fn walk<'s>(_: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let ips = ep9_platform::unwind::native_return_addresses(MAX_FRAMES);
    WALKS.with(|w| w.borrow_mut().push(ips));
    Ok(args.get(0))
}

fn arm() -> Plan {
    Plan {
        control: Control::Threaded,
        count: false,
        ..Plan::default()
    }
}

/// The completion text of `src` in `iso`, or the message of the uncaught exception.
fn text(iso: &mut Isolate, src: &str) -> Result<String, String> {
    iso.register_host_function("sp", 0, sp);
    iso.register_host_function("walk", 1, walk);
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    iso.with_cx(|cx| {
        let v = cx.run_script(unit, "t.js")?;
        Ok(cx.display(v))
    })
    .map_err(|e: ep9_vm::Exception| e.message)
}

/// The id and the instruction starts of the function `name` in the unit of `src`.
fn function(src: &str, name: &str) -> (u32, Vec<u32>) {
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let want: Vec<u16> = name.encode_utf16().collect();
    let i = unit.functions.iter().position(|f| {
        f.name.is_some_and(|sid| {
            let s = unit.string(sid);
            s.len() == want.len() && (0..s.len()).all(|i| s.code_unit(i) == want[i])
        })
    });
    let i = i.unwrap_or_else(|| panic!("no function {name}"));
    let starts = ep9_bytecode::Instructions::new(&unit.functions[i].bytecode)
        .map(|i| i.expect("verified code decodes").offset)
        .collect();
    (i as u32, starts)
}

/// The T0 result of `src`.
fn t0(src: &str) -> Result<String, String> {
    plan(None);
    text(&mut t0_isolate(), src)
}

/// One T1 run at a time: the counts of the direct calls are totals of the process.
static T1_RUN: Mutex<()> = Mutex::new(());

/// The result of `src` with form T code for the functions that `p` takes, and the ranges of the
/// code. In a `tier-stats` build at least `direct` calls of the run were direct ones, and at least
/// `to_t0` calls went from T1 code to a callee in T0.
fn t1(
    src: &str,
    p: Plan,
    direct: u64,
    to_t0: u64,
) -> (Result<String, String>, Vec<core::ops::Range<usize>>) {
    let one = T1_RUN.lock().unwrap_or_else(PoisonError::into_inner);
    let before = ep9_vm::tier::call_frame_counts();
    plan(Some(p));
    let r = text(&mut isolate_with(Dispatch::Sibling), src);
    let offers = seen();
    plan(None);
    let after = ep9_vm::tier::call_frame_counts();
    drop(one);
    if ep9_vm::tier::STATS {
        let n = [after[0] - before[0], after[1] - before[1]];
        println!(
            "{p:?}: {} direct calls, {} calls of a T0 callee",
            n[0], n[1]
        );
        assert!(n[0] >= direct && n[1] >= to_t0, "{p:?}: {n:?}");
    }
    let ok = |s: &t1::Seen| s.result.clone();
    let ranges: Vec<_> = offers.iter().filter_map(|s| ok(s).ok()).collect();
    assert!(!ranges.is_empty(), "{src}: {offers:?}");
    (r, ranges)
}

/// The calls of 1 round (`way(k)`), and `rounds(n)`, with `sp()` after each round. The first loop
/// takes the budget past the record window, so that the calls after it can be direct ones. The
/// spread call is the last one: T1 code leaves for T0 at it, and the rest of `way` runs in T0.
const WAYS: &str = "for (let i = 0; i < 100; i++);
    function leaf(x) { return x + 1; }
    function two(x) { return leaf(x) + leaf(x + 1); }
    function many(a, b, c, d) { return a + (b === undefined ? 1 : b) + (d === undefined ? 2 : d); }
    function This(x) { this.v = x; }
    function Object_(x) { return {v: x + 1}; }
    function Number_(x) { this.v = x + 2; return 7; }
    function bad(x) { if ((x & 3) === 1) throw x; return x; }
    function through(x) { return bad(x) + 1; }
    function finally_(x) { try { return bad(x); } finally { leaf(x); } }
    function caught(f, x) { try { return f(x); } catch (e) { return e * 2; } }
    function cold(x) { return leaf(x) + two(x); }
    function half(x) { let r = leaf(x); r += two(r); return r + leaf(r); }
    const o = { v: 3, m(x) { return this.v + leaf(x); } };
    function way(k) {
      let r = leaf(k) + two(k) + many(k) + many(k, 1, 2, 3, 4) + o.m(k);
      r += new This(k).v + new Object_(k).v + new Number_(k).v;
      r += caught(bad, k) + caught(through, k) + caught(finally_, k);
      r += cold(k) + half(k);
      r += leaf(...[k]) + (0, o.m).name.length;
      return r | 0;
    }
    function rounds(n) { let s = 0; for (let k = 0; k < n; k++) { s = (s + way(k)) | 0; sp(); } return s; }";

/// The rounds of a run of [`WAYS`]. A round takes about 34 budget units and a poll comes each
/// 10,000, so the run has 3 polls, with rounds after each one. A build whose T0 handlers nest
/// ([`t0_nests`]) has native stack for a third of them only, and its addresses are not checked.
const ROUNDS: usize = 900;

/// The ways of T1 code into a host function. Each one has other Rust frames between the text and
/// the host function, so each has a native depth of its own (in a release build on x86-64 linux the
/// second is 32 bytes less deep than the first):
///
/// 1. entry 26 runs the call (`t1_call::host_placed`): the usual way;
/// 2. it leaves the call to entry 22, because a call record is due (the first budget units after a poll: 4
///    or 5 rounds), and entry 22 runs the call;
/// 3. the same with the poll itself due, which takes `slow::call`.
const WAYS_IN: usize = 3;

/// Checks `seen`, the native stack address that a host function saw in each round: at most
/// [`WAYS_IN`] different ones, and the same usual one in each block of 50 rounds. A leak moves each
/// later address: one at each round, or at each call, gives a new address each time, and one on a
/// rare way (a poll, a record) moves the usual address for good. Gives each address, as the bytes
/// above the first usual one, with its number of rounds.
fn stack_is_kept(seen: &[usize]) -> Result<Vec<(isize, usize)>, String> {
    let counts = |part: &[usize]| {
        let mut n = std::collections::BTreeMap::new();
        for a in part {
            *n.entry(*a).or_insert(0usize) += 1;
        }
        n
    };
    let usual: Vec<usize> = seen
        .chunks(50)
        .map(|block| {
            let n = counts(block);
            *n.iter().max_by_key(|(_, n)| **n).expect("a round").0
        })
        .collect();
    let first = usual[0];
    let ways: Vec<_> = counts(seen)
        .into_iter()
        .map(|(a, n)| (a.wrapping_sub(first) as isize, n))
        .collect();
    if ways.len() > WAYS_IN {
        let some = &ways[..WAYS_IN + 1];
        return Err(format!("{} native depths: {some:?}..", ways.len()));
    }
    match usual.iter().position(|a| *a != first) {
        Some(b) => Err(format!(
            "the usual depth moves after round {}: {ways:?}",
            b * 50
        )),
        None => Ok(ways),
    }
}

/// True when this build runs a T0 handler as a real call (a plain debug build), so T0 frames
/// between T1 frames grow the native stack in any case.
fn t0_nests() -> bool {
    let src = "function leaf(x) { return x + 1; }
        for (let i = 0; i < 100; i++) { leaf(i); sp(); }";
    plan(None);
    STACK.with(|s| s.borrow_mut().clear());
    text(&mut isolate_with(Dispatch::Sibling), src).expect("the probe runs");
    STACK.with(|s| s.borrow().iter().any(|a| *a != s.borrow()[0]))
}

#[test]
fn each_way_through_form_t_code_keeps_the_native_stack() {
    guarded(|| {
        let nests = t0_nests();
        let rounds = if nests { ROUNDS / 3 } else { ROUNDS };
        let src = &format!("{WAYS} rounds({rounds});");
        let want = t0(src);
        assert!(want.is_ok(), "{want:?}");
        let (half, starts) = function(src, "half");
        let cold = function(src, "cold").0;
        let in_t0 = Plan {
            skip: Some(cold),
            ..arm()
        };
        let leaves = Plan {
            leave_at: Some(starts[starts.len() / 2]),
            leave_in: Some(half),
            ..arm()
        };
        // At least 23 direct calls in each round, and in 5 of 6 rounds a call of a callee in T0.
        let direct = 23 * rounds as u64;
        let to_t0 = rounds as u64 * 5 / 6;
        for (p, to_t0) in [(arm(), 0), (in_t0, to_t0), (leaves, 0)] {
            STACK.with(|s| s.borrow_mut().clear());
            let (got, _) = t1(src, p, direct, to_t0);
            assert_eq!(got, want, "{p:?}");
            let seen = STACK.with(|s| s.take());
            assert_eq!(seen.len(), rounds, "{p:?}");
            if !nests {
                match stack_is_kept(&seen) {
                    Ok(ways) => println!("(bytes above the usual depth, rounds): {ways:?}"),
                    Err(e) => panic!("{p:?}: {e}"),
                }
            }
        }
    });
}

/// The negative control of [`stack_is_kept`], with addresses as a run on x86-64 gives them: 3 rounds
/// after each poll come from 32 bytes above the usual address.
#[test]
fn the_stack_check_finds_a_leak() {
    let after_poll = |k: usize| k % 291 >= 288;
    // The address in round `k` with `leaked` bytes below the record of the run.
    let at = |k: usize, leaked: usize| 0x7f00_0000 + 32 * usize::from(after_poll(k)) - leaked;
    let run = |leaked: &dyn Fn(usize) -> usize| {
        let seen: Vec<usize> = (0..ROUNDS).map(|k| at(k, leaked(k))).collect();
        stack_is_kept(&seen)
    };
    assert_eq!(run(&|_| 0), Ok(vec![(0, 891), (32, 9)]));
    // 16 bytes at each round, at each poll, at each record, and once in the middle.
    assert!(run(&|k| 16 * k).is_err());
    assert!(run(&|k| 16 * (k / 291)).is_err());
    assert!(run(&|k| 16 * (0..k).filter(|k| after_poll(*k)).count()).is_err());
    assert!(run(&|k| 16 * usize::from(k > ROUNDS / 2)).is_err());
    // A leak of the distance of the two ways gives no third address, but it moves the usual one.
    assert!(run(&|k| 32 * usize::from(k > ROUNDS / 2)).is_err());
}

#[test]
fn a_native_walk_passes_direct_callees() {
    guarded(|| {
        // The spread call returns into the main text, where the unwind rows of the entry hold. The
        // other call returns into a cold block at the end, where those of a resume pad hold.
        let src = "for (let i = 0; i < 100; i++);
            function f5(x) { return walk(...[x]) + walk(0) + 1; }
            function f4(x) { return f5(x) + 1; }
            function f3(x) { return f4(x) + 1; }
            function F2(x) { this.v = f3(x) + 1; }
            function f1(x) { return new F2(x).v + 1; }
            function run(n) { let s = 0; for (let k = 0; k < n; k++) s = f1(s); return s; }
            run(20);";
        let want = t0(src);
        assert_eq!(want, Ok("100".into()));
        // The Rust frames under every walk of this thread.
        let here = ep9_platform::unwind::native_return_addresses(MAX_FRAMES);
        let base = &here[here.len() - 2..];
        WALKS.with(|w| w.borrow_mut().clear());
        let (got, ranges) = t1(src, arm(), 70, 0);
        assert_eq!(got, want);
        let walks = WALKS.with(|w| w.take());
        assert_eq!(walks.len(), 40);
        let text = |ip: &usize| ranges.iter().any(|r| r.contains(ip));
        for walk in &walks {
            assert_eq!(walk.iter().filter(|ip| text(ip)).count(), 1, "{walk:x?}");
            assert!(walk.ends_with(base), "{walk:x?} ends with {base:x?}");
        }
    });
}

#[test]
fn a_leave_in_a_direct_callee() {
    guarded(|| {
        let src = "for (let i = 0; i < 100; i++);
            function leaf(x) { return x * 3; }
            function mid(x) { let r = 0; try { r = leaf(x) + leaf(x + 1); if (x === 7) throw r; } catch (e) { r = -e; } return r; }
            function out(x) { const a = mid(x); const b = mid(a & 7); return a + b + leaf(b); }
            function run(n) { let s = 0; for (let k = 0; k < n; k++) s = (s + out(k)) | 0; return s; }
            run(40);";
        let want = t0(src);
        assert!(want.is_ok(), "{want:?}");
        let (mid, starts) = function(src, "mid");
        assert!(starts.len() > 10, "{starts:?}");
        for at in starts {
            let p = Plan {
                leave_at: Some(at),
                leave_in: Some(mid),
                ..arm()
            };
            assert_eq!(t1(src, p, 100, 0).0, want, "a leave at {at}");
        }
    });
}
