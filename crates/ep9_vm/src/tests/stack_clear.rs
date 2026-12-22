//! The clear of the dead native stack at the interrupt polls (`interp/stack_clear.rs`; H10).
//!
//! The host function `step` keeps a linked list and holds only its last node, so every node
//! before it is dead. Its second call paints the stack below it with the address of the first
//! node, and each call collects below a frame with a hole of 4 KiB that nobody writes: the
//! painted words are then roots, as the word of JetStream splay on windows-x64 was. The first
//! node holds all later ones, so without a clear the heap grows by one node with each call.
//! `step` ends with a budget of 0, so the next unit of the program polls.
//!
//! ```text
//! step 1: new node, first node dead, paint, GC (the first node lives), budget 0
//! poll:   clear
//! step 2: new node, GC (the first node dies) ... step 40: the heap has the size of step 2
//! ```
//!
//! | Test | The poll |
//! |---|---|
//! | `a_stale_word_below_a_loop_dies` | `JumpLoop` |
//! | `a_stale_word_below_a_recursion_dies` | the call path (`slow::call_polled`); no loop |
//! | `a_stale_word_below_a_callback_loop_dies` | a function entry from Rust (`call::poll`); no loop, no call from bytecode |
//! | `a_stale_word_from_an_entry_dies_in_the_next` | none: `Isolate::with_cx` clears |

use core::cell::{Cell, RefCell};
use core::hint::black_box;
use core::mem::MaybeUninit;

use ep9_bytecode::{FunctionId, VerifiedUnit};
use ep9_heap::{GlobalHandle, WeakHandle};

use super::{Asm, config, isolate, meta, on_big_stack, unit};
use crate::runtime::val;
use crate::{Args, Cx, Dispatch, Isolate, JsResult, Local};

/// The calls of `step` in one run.
const STEPS: usize = 40;
/// The bytes of the string that each node holds. A small cell right behind its node: a live word
/// that names the cell behind a node keeps the node too (the end rule of the scan).
const PAD: usize = 4096;
/// The painted words below `step`, and the words of the hole: the hole lies inside the paint.
const PAINT: usize = 1024;
const HOLE: usize = 512;

/// The list of one run. The addresses are kept as their complement: only the test's stack
/// frames may hold a word that names a node.
struct List {
    last: GlobalHandle,
    first: WeakHandle,
    not_first: usize,
    /// After each GC: is the first node alive, and the marked bytes.
    seen: Vec<(bool, usize)>,
}

thread_local! {
    static LIST: RefCell<Option<List>> = const { RefCell::new(None) };
    static BUDGET: Cell<i64> = const { Cell::new(0) };
}

/// Adds a node at the end of the list and gives the number of nodes before it.
#[inline(never)]
fn link(cx: &mut Cx<'_>) -> JsResult<usize> {
    let node = cx.new_object();
    let pad = cx.new_string(&"x".repeat(PAD))?;
    cx.set(node, "pad", pad, true)?;
    let heap = &cx.inner().rt().heap;
    let last = LIST.with_borrow(|l| l.as_ref().map(|l| (l.last, l.seen.len())));
    let Some((last, n)) = last else {
        let first = node.bits();
        LIST.set(Some(List {
            last: heap.new_global(val(first)),
            first: heap.new_weak(val(first)),
            not_first: !(first as usize),
            seen: Vec::new(),
        }));
        return Ok(0);
    };
    let before = Local::<crate::JsObject>::from_bits(heap.global(last).to_bits());
    cx.set(before, "next", node, true)?;
    cx.inner().rt().heap.set_global(last, val(node.bits()));
    Ok(n)
}

/// Writes the address of the first node into every word of 8 KiB below the caller.
#[inline(never)]
fn paint() {
    let mut words = [LIST.with_borrow(|l| !l.as_ref().unwrap().not_first); PAINT];
    black_box(&mut words);
}

/// A collection below a frame with a hole: 4 KiB that no code writes.
#[inline(never)]
fn collect_below_a_hole(cx: &mut Cx<'_>) {
    let mut hole = MaybeUninit::<[usize; HOLE]>::uninit();
    black_box(hole.as_mut_ptr());
    cx.collect_garbage();
    black_box(hole.as_mut_ptr());
}

/// One node more, then a collection. True while the program should go on.
fn step<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = link(cx)?;
    if n == 1 {
        paint();
    }
    collect_below_a_hole(cx);
    let heap = &cx.inner().rt().heap;
    LIST.with_borrow_mut(|l| {
        let l = l.as_mut().unwrap();
        l.seen
            .push((heap.weak(l.first).is_some(), heap.stats().last_marked_bytes));
    });
    cx.inner().budget = BUDGET.get();
    Ok(Local::boolean(n + 1 < STEPS))
}

/// Calls its argument until it gives false.
fn each<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = args.get(0);
    while cx.call(f, Local::undefined(), &[])?.as_bool() == Some(true) {}
    Ok(Local::undefined())
}

/// The isolate of the tests, on a dispatch whose native stack depth is constant (a debug build
/// has no tail calls: only the match loop has it there).
fn new(dispatch: Dispatch) -> Isolate {
    let mut iso = isolate(config(dispatch, false));
    iso.register_host_function("step", 0, step);
    iso.register_host_function("each", 1, each);
    LIST.set(None);
    BUDGET.set(0);
    iso
}

const DISPATCHES: &[Dispatch] = if cfg!(debug_assertions) {
    &[Dispatch::Match]
} else {
    Dispatch::ALL
};

/// Runs the unit of `make` and checks the list that it left.
fn check(make: fn() -> VerifiedUnit) {
    for &d in DISPATCHES {
        on_big_stack(move || {
            let mut iso = new(d);
            iso.with_cx(|cx| cx.run_script(make(), "stack_clear.js").map(|_| ()))
                .unwrap();
            bounded(d.name());
        });
    }
}

/// The painted words kept the first node for the GC of the same call only, and the marked
/// bytes stay at those of the third call.
fn bounded(label: &str) {
    let seen = LIST.with_borrow(|l| l.as_ref().unwrap().seen.clone());
    assert_eq!(seen.len(), STEPS, "{label}");
    assert!(
        seen[1].0,
        "{label}: the painted words are no roots: {seen:?}"
    );
    assert!(
        seen[2..].iter().all(|s| !s.0),
        "{label}: a stale word keeps the first node: {seen:?}"
    );
    let (then, now) = (seen[2].1, seen[STEPS - 1].1);
    assert!(
        now < then + 4 * PAD,
        "{label}: the heap grows from {then} to {now} bytes: {seen:?}"
    );
}

#[test]
fn a_stale_word_below_a_loop_dies() {
    // while (step()) {}
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let f = s.b.new_register();
        s.lda_global("step");
        s.b.star(f);
        let head = s.b.bound_label();
        let exit = s.b.new_label();
        s.b.call_undefined_receiver0(f, s.call).jump_if_false(exit);
        s.b.jump_loop(head, 0, s.loop_);
        s.b.bind(exit);
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    check(make);
}

#[test]
fn a_stale_word_below_a_recursion_dies() {
    // r = function r() { if (step()) r(); }; r();
    fn make() -> VerifiedUnit {
        let mut r = Asm::new(meta("r", 0, 0, 0, 0));
        let f = r.b.new_register();
        let exit = r.b.new_label();
        r.lda_global("step");
        r.b.star(f)
            .call_undefined_receiver0(f, r.call)
            .jump_if_false(exit);
        r.lda_global("r");
        r.b.star(f).call_undefined_receiver0(f, r.call);
        r.b.bind(exit);
        r.b.lda_undefined().return_();
        let mut s = Asm::script(0);
        let f = s.b.new_register();
        let k = s.b.function_constant(FunctionId(1));
        s.b.create_closure(k, s.closure, 0).star(f);
        s.sta_global("r");
        s.b.call_undefined_receiver0(f, s.call);
        s.b.lda_undefined().return_();
        unit("", vec![s.finish(), r.finish()])
    }
    check(make);
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "a nested match loop has a frame of 250 KiB without optimizations, far more than one clear"
)]
fn a_stale_word_below_a_callback_loop_dies() {
    // each(function f() { return step(); });
    fn make() -> VerifiedUnit {
        let mut c = Asm::new(meta("f", 0, 0, 0, 0));
        let f = c.b.new_register();
        c.lda_global("step");
        c.b.star(f).call_undefined_receiver0(f, c.call).return_();
        let mut s = Asm::script(0);
        let (f, a) = (s.b.new_register(), s.b.new_register());
        let k = s.b.function_constant(FunctionId(1));
        s.b.create_closure(k, s.closure, 0).star(a);
        s.lda_global("each");
        s.b.star(f).call_undefined_receiver1(f, a, s.call);
        s.b.lda_undefined().return_();
        unit("", vec![s.finish(), c.finish()])
    }
    check(make);
}

#[test]
fn a_stale_word_from_an_entry_dies_in_the_next() {
    // No poll at all: each entry from the host calls `step` once.
    on_big_stack(|| {
        let mut iso = new(Dispatch::DEFAULT);
        BUDGET.set(1 << 40);
        for _ in 0..STEPS {
            iso.with_cx(|cx| {
                let f = cx.global_binding("step")?.expect("a global");
                cx.call(f, Local::undefined(), &[]).map(|_| ())
            })
            .unwrap();
        }
        bounded("with_cx");
    });
}
