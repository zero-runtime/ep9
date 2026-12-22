//! The clear of the dead native stack at the loop poll of T1 code (H10; `ep9_vm`
//! `interp/stack_clear.rs`, `RuntimeTable` entry `poll_loop`).
//!
//! The host function `hStep` links a new node to the last node of a list every [`EVERY`] calls
//! and collects below a frame with a hole of 4 KiB that nobody writes. The global object holds
//! only the last node, so all nodes before it are dead. One call paints the stack below it with
//! the first node: the hole then holds a stale root, and the first node holds every later one.
//! The T1 loop goes on and its back edges use up the budget between two collections, so its poll
//! clears the stack. The marked bytes of the last collection must not hold the list.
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

use std::cell::Cell;
use std::hint::black_box;
use std::mem::MaybeUninit;

use ep9_vm::{Args, Cx, Isolate, JsResult, Local};
use t1::{Plan, isolate, plan, run, seen, t0_isolate};

/// Calls of `hStep` for each new node and collection: more than one interrupt budget (10,000 and
/// a jitter below 1,000) of back edges.
const EVERY: u32 = 12_000;
/// The nodes of a run.
const NODES: u32 = 24;
/// The bytes of the string that each node holds. A small cell right behind its node: a live word
/// that names the cell behind a node keeps the node too (the end rule of the scan).
const PAD: usize = 4 << 10;

thread_local! {
    static CALLS: Cell<u32> = const { Cell::new(0) };
    static PAINT: Cell<bool> = const { Cell::new(false) };
}

#[inline(never)]
fn link(cx: &mut Cx<'_>, first: bool) -> JsResult<()> {
    let g = cx.global();
    let node = cx.new_object();
    let pad = cx.new_string(&"x".repeat(PAD))?;
    cx.set(node, "pad", pad, true)?;
    if !first {
        let last = cx.get(g, "last")?;
        let last = cx.to_object(last)?;
        cx.set(last, "next", node, true)?;
    }
    cx.set(g, "last", node, true)?;
    Ok(())
}

/// Writes the last node into every word of 8 KiB below the caller.
#[inline(never)]
fn paint(cx: &mut Cx<'_>) -> JsResult<()> {
    let g = cx.global();
    let mut words = [cx.get(g, "last")?; 1024];
    black_box(&mut words);
    Ok(())
}

/// A collection below a frame with a hole: 4 KiB that no code writes.
#[inline(never)]
fn collect_below_a_hole(cx: &mut Cx<'_>) {
    let mut hole = MaybeUninit::<[usize; 512]>::uninit();
    black_box(hole.as_mut_ptr());
    cx.collect_garbage();
    black_box(hole.as_mut_ptr());
}

fn h_step<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = CALLS.get();
    CALLS.set(n + 1);
    if n.is_multiple_of(EVERY) {
        link(cx, n == 0)?;
        if n == 0 && PAINT.get() {
            paint(cx)?;
        }
        collect_below_a_hole(cx);
    }
    Ok(Local::undefined())
}

/// The marked bytes of the last collection of a run of the loop.
fn marked(iso: &mut Isolate, painted: bool) -> usize {
    CALLS.set(0);
    PAINT.set(painted);
    iso.register_host_function("hStep", 0, h_step);
    // The first call of `work` is its offer, with no iteration; the second runs its T1 code.
    let src = format!(
        "function work(n) {{ let i = 0; for (; i < n; i++) hStep(); return i; }}
         work(0); work({});",
        EVERY * NODES
    );
    assert_eq!(run(iso, &src), Ok(Some((EVERY * NODES) as i32)));
    assert_eq!(CALLS.get(), EVERY * NODES);
    iso.gc_stats().last_marked_bytes
}

/// The marked bytes with a stale word and without one: equal, or the list lives.
fn check(t1: bool) {
    let bytes_of = |painted| {
        plan(t1.then(Plan::default));
        let bytes = marked(&mut if t1 { isolate() } else { t0_isolate() }, painted);
        let offers = seen();
        plan(None);
        assert!(
            !t1 || offers
                .iter()
                .any(|s| s.function_id != 0 && s.result.is_ok()),
            "`work` has no T1 code: {offers:?}"
        );
        bytes
    };
    let (clean, painted) = (bytes_of(false), bytes_of(true));
    assert!(
        painted < clean + 2 * PAD,
        "{painted} bytes marked with a stale word, {clean} without"
    );
}

#[test]
fn a_stale_word_below_a_t1_loop_dies() {
    check(true);
}

#[test]
fn a_stale_word_below_a_t0_loop_dies() {
    check(false);
}
