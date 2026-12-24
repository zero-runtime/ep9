//! The budget GC at the loop poll of T1 code (H10; `ep9_vm` `interp/stack_clear.rs`,
//! `RuntimeTable` entry `poll_loop`), and in a generator.
//!
//! The host function `hStep` links a new node to the last node of a list; the global object holds
//! only the last one, so all nodes before it are dead. Then it paints the stack below it with the
//! address of the first node, and allocates below a frame with a hole of 4 KiB that nobody
//! writes. A GC in there would keep the whole list. The loop after the call uses up the units, so
//! the GC that `hStep` asks for runs at a poll, above those frames. (That the poll clears the stack
//! first: `ep9_vm` `tests/gc_at_poll.rs`, for each poll of the runtime table.)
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

use ep9_vm::tier::TierStart;
use ep9_vm::{Args, Cx, ExecOptions, Isolate, IsolateConfig, JsResult, Local};
use t1::{HOOKS, Plan, plan, run, seen};

/// The first budget: a GC may wait for 1 page (256 KiB) more.
const BUDGET: usize = 4 << 20;
/// The bytes of the string of a node, and of a dead string.
const PAD: usize = 4 << 10;
/// The dead strings of one `hStep`: 128 KiB, so no request passes the bound.
const STRINGS: usize = 32;
/// The calls of `hStep` in a run: 25 MiB.
const STEPS: u32 = 200;
/// More back edges than one period of the units (10,000 and a jitter below 1,000).
const SPIN: u32 = 12_000;

thread_local! {
    static CALLS: Cell<u32> = const { Cell::new(0) };
    static PAINT: Cell<bool> = const { Cell::new(false) };
    /// The complement of the address of the first node: no word of the test names it.
    static NOT_FIRST: Cell<u64> = const { Cell::new(0) };
}

#[inline(never)]
fn link(cx: &mut Cx<'_>, first: bool) -> JsResult<()> {
    let g = cx.global();
    let node = cx.new_object();
    let pad = cx.new_string(&"x".repeat(PAD))?;
    cx.set(node, "pad", pad, true)?;
    if first {
        // SAFETY: a `Local` is one word, the bits of its value (`transmute` checks the size).
        NOT_FIRST.set(!unsafe { std::mem::transmute::<Local<'_, _>, u64>(node) });
    } else {
        let last = cx.get(g, "last")?;
        let last = cx.to_object(last)?;
        cx.set(last, "next", node, true)?;
    }
    cx.set(g, "last", node, true)?;
    Ok(())
}

/// Writes the address of the first node into every word of 8 KiB below the caller.
#[inline(never)]
fn paint() {
    let mut words = [!NOT_FIRST.get(); 1024];
    black_box(&mut words);
}

#[inline(never)]
fn allocate_below_a_hole(cx: &mut Cx<'_>) -> JsResult<()> {
    let mut hole = MaybeUninit::<[usize; 512]>::uninit();
    black_box(hole.as_mut_ptr());
    let text = "y".repeat(PAD);
    for _ in 0..STRINGS {
        black_box(cx.new_string(&text)?);
    }
    black_box(hole.as_mut_ptr());
    Ok(())
}

fn h_step<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = CALLS.get();
    CALLS.set(n + 1);
    link(cx, n == 0)?;
    if n > 0 && PAINT.get() {
        paint();
    }
    allocate_below_a_hole(cx)?;
    Ok(Local::undefined())
}

fn new(t1: bool, painted: bool) -> Isolate {
    let mut config = IsolateConfig::default();
    config.heap.initial_budget = BUDGET;
    // Every GC is a full one: a minor GC frees no old node.
    config.heap.generational = false;
    let mut exec = ExecOptions::jit();
    if t1 {
        exec = exec.tier_hooks(&HOOKS, TierStart::FirstEntry);
    }
    plan(t1.then(Plan::default));
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    CALLS.set(0);
    PAINT.set(painted);
    iso.register_host_function("hStep", 0, h_step);
    iso
}

/// The marked bytes of the last GC of a run of the loop.
fn marked(t1: bool, painted: bool) -> usize {
    let mut iso = new(t1, painted);
    let before = iso.gc_stats().collections;
    // The first call of `work` is its offer, with no iteration; the second runs its T1 code.
    let src = format!(
        "function work(n) {{ let i = 0; for (; i < n; i++) {{ hStep(); for (let j = 0; j < {SPIN}; j++); }} return i; }}
         work(0); work({STEPS});"
    );
    assert_eq!(run(&mut iso, &src), Ok(Some(STEPS as i32)));
    assert_eq!(CALLS.get(), STEPS);
    let offers = seen();
    assert!(
        !t1 || offers
            .iter()
            .any(|s| s.function_id != 0 && s.result.is_ok()),
        "`work` has no T1 code: {offers:?}"
    );
    assert!(iso.gc_stats().collections >= before + 4);
    iso.gc_stats().last_marked_bytes
}

/// The marked bytes with the dirty words and without them: equal, or the list lives.
fn check(t1: bool) {
    let (clean, painted) = (marked(t1, false), marked(t1, true));
    assert!(
        painted < clean + 4 * PAD,
        "{painted} bytes marked with dirty words, {clean} without"
    );
}

#[test]
fn a_dirty_word_below_a_t1_loop_dies() {
    check(true);
}

#[test]
fn a_dirty_word_below_a_t0_loop_dies() {
    check(false);
}

/// The frame of a generator is on the stack at the poll, and goes to the heap at the next
/// `yield`: the values in it live over both. (An async function: `ep9_builtins`
/// `tests/gc_at_poll.rs`.)
#[test]
fn a_generator_keeps_its_values_over_a_gc_at_a_poll() {
    for t1 in [false, true] {
        let mut iso = new(t1, true);
        let before = iso.gc_stats().collections;
        let src = format!(
            "function* g(n) {{ let o = {{ v: 0 }}; for (let i = 0; i < n; i++) {{
               hStep(); for (let j = 0; j < {SPIN}; j++); o = {{ v: o.v + 1 }}; yield o.v; }} }}
             var s = 0; for (const v of g(100)) s += v; s;"
        );
        assert_eq!(run(&mut iso, &src), Ok(Some((1..=100).sum())));
        assert!(iso.gc_stats().collections >= before + 2);
        plan(None);
    }
}
