//! The budget GC at an interrupt poll, with a clear stack below it (`interp/stack_clear.rs`; H10).
//!
//! The situation of JetStream splay on windows-x64, built by hand. The host function `step` keeps
//! a linked list and holds only its last node, so every node before it is dead. It paints the
//! stack below it with the address of the first node (the dirty word), then allocates below a
//! frame with a hole of 4 KiB that nobody writes, until the budget is spent. A GC in that
//! allocation reads the painted words, and the first node holds all later ones.
//!
//! ```text
//! step:  new node, paint, [hole] allocate --budget spent--> a GC here: the first node lives
//!                                          \-> a request; step returns
//! poll:  the GC, far above the painted words: the first node dies
//! ```
//!
//! That shows where the GC runs, not that the stack is clear: the frames of a GC at a poll reach
//! only a part of the painted words. The clear has its own test: the host function `poll_here` is
//! itself the caller of the poll, so the words right below it are painted, and a root source counts
//! those that are left while the GC runs.
//!
//! | Test | Checks |
//! |---|---|
//! | `a_dirty_word_in_a_hole_dies_at_a_loop_poll` | the GC runs at the `JumpLoop`, once per request; the control without polls keeps the list |
//! | `a_gc_at_a_poll_runs_over_a_clear_stack` | the clear of each poll that runs a GC (T0, the two polls of the runtime table); the control clears nothing |
//! | `the_home_space_is_clear` | Win64: the clear zeroes the home space of its caller too |
//! | `a_poll_near_the_trigger_comes_sooner` | `slow::interrupt` takes the units of `Heap::poll_units` |
//! | `a_nested_loop_answers_the_request_of_its_caller` | a request made below a host function, answered in a callback |
//! | `a_request_waits_over_runs_and_calls` | a run that ends with a request, polls at calls, then one GC at a loop |
//! | `a_loop_without_a_poll_collects_in_place` | the bound, in a host function |

use core::cell::{Cell, RefCell};
use core::hint::black_box;
use core::mem::MaybeUninit;

use ep9_bytecode::{FunctionId, Opcode, OperandKind, VerifiedUnit};
use ep9_heap::{GlobalHandle, WeakHandle};
use ep9_value::Value;

use super::{Asm, config, isolate, meta, on_big_stack, unit};
use crate::error::FrameRef;
use crate::interp;
use crate::native::{NativeCx, RUNTIME_TABLE};
use crate::runtime::val;
use crate::{Args, Cx, Dispatch, Isolate, JsResult, Local};

/// The calls of `step` in one run.
const STEPS: usize = 12;
/// The first budget; its bound is 1 page.
const BUDGET: usize = 4 << 20;
/// The bytes of the string that each node holds, and of a dead string. A small cell right behind
/// its node: a live word that names the cell behind a node keeps the node too (the end rule).
const PAD: usize = 4096;
/// The painted words below `step`, and the words of the hole: the hole lies inside the paint.
const PAINT: usize = 1024;
const HOLE: usize = 512;

/// The list of one run. The address is kept as its complement: only the test's stack frames may
/// hold a word that names a node.
struct List {
    last: GlobalHandle,
    first: WeakHandle,
    /// The first node while `link` runs, if it still lives: see `hold_first`.
    held: GlobalHandle,
    not_first: usize,
    /// At the end of each step: GCs so far, and is the first node alive.
    seen: Vec<(u64, bool)>,
}

thread_local! {
    static LIST: RefCell<Option<List>> = const { RefCell::new(None) };
    /// `step` allocates this many strings, or (0) until a GC waits.
    static STRINGS: Cell<usize> = const { Cell::new(0) };
}

/// Holds the first node, if it still lives, or lets it go. A step of the control allocates a bit
/// more than a budget, so after some steps its GC can run in `link`, before the stack is painted.
/// That GC must not free the list. A GC after `link` finds no more than the painted words.
#[inline(never)]
fn hold_first(cx: &mut Cx<'_>, hold: bool) {
    let heap = &cx.inner().rt().heap;
    LIST.with_borrow(|l| {
        if let Some(l) = l {
            let first = heap.weak(l.first).filter(|_| hold);
            heap.set_global(l.held, first.unwrap_or(Value::UNDEFINED));
        }
    });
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
            held: heap.new_global(Value::UNDEFINED),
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

/// Dead strings from below a frame with a hole: 4 KiB that no code writes.
#[inline(never)]
fn allocate_below_a_hole(cx: &mut Cx<'_>) -> JsResult<()> {
    let mut hole = MaybeUninit::<[usize; HOLE]>::uninit();
    black_box(hole.as_mut_ptr());
    let text = "y".repeat(PAD);
    let n = STRINGS.get();
    for i in 0.. {
        let end = if n == 0 {
            cx.inner().rt().heap.gc_asked()
        } else {
            i == n
        };
        if end {
            break;
        }
        assert!(n != 0 || i < 2 * BUDGET / PAD, "no GC waits for a poll");
        black_box(cx.new_string(&text)?);
    }
    black_box(hole.as_mut_ptr());
    Ok(())
}

/// One node more, then the budget is spent. True while the program should go on. The units end
/// here, so the next one polls.
fn step<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    hold_first(cx, true);
    let n = link(cx)?;
    hold_first(cx, false);
    if n > 0 {
        paint();
    }
    allocate_below_a_hole(cx)?;
    let heap = &cx.inner().rt().heap;
    LIST.with_borrow_mut(|l| {
        let l = l.as_mut().unwrap();
        l.seen
            .push((heap.stats().collections, heap.weak(l.first).is_some()));
    });
    cx.inner().budget = 0;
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

fn new(dispatch: Dispatch, strings: usize) -> Isolate {
    let mut c = config(dispatch, false);
    c.heap.initial_budget = BUDGET;
    // Every GC is a full one: a minor GC frees no old node.
    c.heap.generational = false;
    let mut iso = isolate(c);
    iso.register_host_function("step", 0, step);
    iso.register_host_function("each", 1, each);
    // The GCs of the setup do not count, and the first budget is whole.
    iso.collect_garbage();
    LIST.set(None);
    STRINGS.set(strings);
    iso
}

/// The dispatches with a constant native stack depth: a debug build has no tail calls, so only
/// the match loop has it there.
const DISPATCHES: &[Dispatch] = if cfg!(debug_assertions) {
    &[Dispatch::Match]
} else {
    Dispatch::ALL
};

fn run(iso: &mut Isolate, unit: VerifiedUnit) {
    iso.with_cx(|cx| cx.run_script(unit, "gc_at_poll.js").map(|_| ()))
        .unwrap();
}

fn seen() -> Vec<(u64, bool)> {
    LIST.with_borrow(|l| l.as_ref().unwrap().seen.clone())
}

/// `while (step()) {}`
fn step_loop(s: &mut Asm) {
    let f = s.b.new_register();
    s.lda_global("step");
    s.b.star(f);
    let head = s.b.bound_label();
    let exit = s.b.new_label();
    s.b.call_undefined_receiver0(f, s.call).jump_if_false(exit);
    s.b.jump_loop(head, 0, s.loop_);
    s.b.bind(exit);
}

fn loop_script() -> VerifiedUnit {
    let mut s = Asm::script(0);
    step_loop(&mut s);
    s.b.lda_undefined().return_();
    unit("", vec![s.finish()])
}

/// Each step but the last had its GC at the poll after it, and that GC freed the first node.
fn one_gc_per_poll(label: &str, seen: &[(u64, bool)]) {
    assert_eq!(seen.len(), STEPS, "{label}");
    let base = seen[0].0;
    for (i, &(gcs, first)) in seen.iter().enumerate() {
        assert_eq!(gcs - base, i as u64, "{label}: step {i}: {seen:?}");
        // Step 0: the first node is the last one. Its GC keeps it: step 1 links the next node.
        assert_eq!(first, i < 2, "{label}: step {i}: {seen:?}");
    }
}

#[test]
fn a_dirty_word_in_a_hole_dies_at_a_loop_poll() {
    for &d in DISPATCHES {
        on_big_stack(move || {
            let mut iso = new(d, 0);
            run(&mut iso, loop_script());
            one_gc_per_poll(d.name(), &seen());

            // The control: the same strings with no request. The GC runs in the allocation, and
            // the painted words hold the list.
            let mut iso = new(d, BUDGET / PAD + 100);
            iso.heap().set_gc_at_polls(false);
            run(&mut iso, loop_script());
            let seen = seen();
            assert!(seen[STEPS - 1].0 > seen[0].0 + 2, "{}: {seen:?}", d.name());
            assert!(
                seen.iter().all(|s| s.1),
                "{}: the painted words are no roots: {seen:?}",
                d.name()
            );
        });
    }
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "a nested match loop has a frame of 250 KiB without optimizations, far more than one clear"
)]
fn a_nested_loop_answers_the_request_of_its_caller() {
    // each(function f() { while (step()) {} });
    fn make() -> VerifiedUnit {
        let mut c = Asm::new(meta("f", 0, 0, 0, 0));
        step_loop(&mut c);
        c.b.lda_undefined().return_();
        let mut s = Asm::script(0);
        let (f, a) = (s.b.new_register(), s.b.new_register());
        let k = s.b.function_constant(FunctionId(1));
        s.b.create_closure(k, s.closure, 0).star(a);
        s.lda_global("each");
        s.b.star(f).call_undefined_receiver1(f, a, s.call);
        s.b.lda_undefined().return_();
        unit("", vec![s.finish(), c.finish()])
    }
    for &d in DISPATCHES {
        on_big_stack(move || {
            let mut iso = new(d, 0);
            run(&mut iso, make());
            one_gc_per_poll(d.name(), &seen());
        });
    }
}

#[test]
fn a_request_waits_over_runs_and_calls() {
    // step(); step(); step();
    fn calls() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let f = s.b.new_register();
        let g = s.b.new_register();
        let k = s.b.function_constant(FunctionId(1));
        s.b.create_closure(k, s.closure, 0).star(g);
        s.lda_global("step");
        s.b.star(f);
        for _ in 0..3 {
            s.b.call_undefined_receiver0(f, s.call);
            s.b.call_undefined_receiver0(g, s.call);
        }
        s.b.lda_undefined().return_();
        let mut c = Asm::new(meta("g", 0, 0, 0, 0));
        c.b.lda_undefined().return_();
        unit("", vec![s.finish(), c.finish()])
    }
    for &d in Dispatch::ALL {
        on_big_stack(move || {
            let mut iso = new(d, 0);
            let before = iso.heap().stats().collections;
            run(&mut iso, calls());
            assert_eq!(iso.heap().stats().collections, before, "{}", d.name());
            assert!(iso.heap().gc_asked(), "{}: the run ends", d.name());
            run(&mut iso, calls());
            assert_eq!(iso.heap().stats().collections, before, "{}", d.name());
            assert!(iso.heap().gc_asked());
            // 6 steps ran. The loop makes 6 more: the first back edge answers the old request,
            // and each later one the request of its step.
            run(&mut iso, loop_script());
            assert_eq!(seen().len(), STEPS);
            assert_eq!(iso.heap().stats().collections, before + 5, "{}", d.name());
            assert!(iso.heap().gc_asked(), "the last step polls no more");
            iso.collect_garbage();
            assert!(!iso.heap().gc_asked());
            iso.verify_heap().unwrap();
        });
    }
}

#[test]
fn a_loop_without_a_poll_collects_in_place() {
    on_big_stack(|| {
        let mut iso = new(Dispatch::DEFAULT, 4 * BUDGET / PAD);
        let before = iso.heap().stats().collections;
        run(&mut iso, loop_script());
        // Each step allocates 4 budgets: 3 GCs in place, or 4 with what the poll left.
        let gcs = iso.heap().stats().collections - before;
        let steps = STEPS as u64;
        assert!((3 * steps..=5 * steps).contains(&gcs), "{gcs} GCs");
        iso.verify_heap().unwrap();
    });
}

// ---- the clear -------------------------------------------------------------------------------

/// A word that names no cell and that no other code writes.
const DIRT: usize = 0x5AA5_C33C_0FF0_9669;
/// The dirty words below `poll_here`: 7 KiB, less than one clear.
const DIRTY: usize = 896;

/// The polls that run a GC, and whether the poll may clear.
const POLLS: [(&str, bool); 6] = [
    ("interrupt_at", false),
    ("interrupt_at", true),
    ("poll", false),
    ("poll", true),
    ("poll_loop", false),
    ("poll_loop", true),
];

thread_local! {
    /// The stack pointer of `poll_here` while it polls, else 0.
    static CALLER: Cell<usize> = const { Cell::new(0) };
    /// The dirty words between the GC and `CALLER`, for each of `POLLS`.
    static LEFT: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

#[inline(never)]
fn paint_dirt() {
    let mut words = [DIRT; DIRTY];
    black_box(&mut words);
}

/// The bytecode offset and the feedback slot of the `JumpLoop` of the frame `fp`.
fn jump_loop(fp: *mut u64) -> (u32, u64) {
    let fi = FrameRef(fp).info();
    // SAFETY: the code of a loaded function: `code_len` bytes that live as long as it.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let mut at = 0;
    loop {
        let insn = ep9_bytecode::decode_at(code, at).unwrap();
        if insn.opcode == Opcode::JumpLoop {
            let operands = insn.opcode.info().operands;
            let i = operands
                .iter()
                .position(|o| matches!(o.kind, OperandKind::Slot));
            return (at, u64::from(insn.operand(i.unwrap()) as u32));
        }
        at = insn.next_offset();
    }
}

/// Asks for a GC, paints the stack right below this frame, and calls the next of [`POLLS`] as its
/// owner does: the T0 handler or T1 code. True while there are more.
fn poll_here<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    allocate_below_a_hole(cx)?;
    let n = LEFT.with_borrow(Vec::len);
    let (poll, clears) = POLLS[n];
    let cx = cx.inner();
    // The frame of this function, and the JS frame below it, which polls.
    let own = cx.rt().stack().fp();
    let fp = FrameRef(own).caller().0;
    let (off, slot) = jump_loop(fp);
    let pc = FrameRef(fp).info().code.wrapping_add(off as usize);
    let limit = cx.native_limit;
    if !clears {
        // A limit above the stack pointer: nothing is cleared. Only native code reads the field.
        cx.native_limit = ep9_platform::current_thread_stack_bounds().unwrap().high;
    }
    let gcs = cx.rt().heap.stats().collections;
    let native = core::ptr::from_mut(cx).cast::<NativeCx>();
    LEFT.with_borrow_mut(|l| l.push(0));
    paint_dirt();
    CALLER.set(ep9_platform::stack_pointer());
    // SAFETY: the Cx of this isolate, its live top frame, and a `JumpLoop` of that frame.
    let r = unsafe {
        match poll {
            "interrupt_at" => interp::slow::interrupt_at(&mut *native.cast::<interp::Cx>(), fp, pc),
            "poll" => (RUNTIME_TABLE.poll)(native, fp, off),
            _ => (RUNTIME_TABLE.tail.poll_loop)(native, fp, off, slot),
        }
    };
    CALLER.set(0);
    // SAFETY: as above; the poll is over.
    let cx = unsafe { &mut *native.cast::<interp::Cx>() };
    cx.native_limit = limit;
    cx.rt().stack().set_fp(own);
    assert_ne!(r, 0, "{poll}");
    assert_eq!(
        cx.rt().heap.stats().collections,
        gcs + 1,
        "{poll} runs the GC"
    );
    Ok(Local::boolean(n + 1 < POLLS.len()))
}

#[test]
fn a_gc_at_a_poll_runs_over_a_clear_stack() {
    on_big_stack(|| {
        let mut iso = new(Dispatch::DEFAULT, 0);
        iso.register_host_function("step", 0, poll_here);
        LEFT.set(Vec::new());
        // Runs in each GC, below all frames between the poll and the scan of the stack. It counts
        // in the range of one clear only: the GC itself goes deeper, and can copy a dirty word.
        iso.heap().add_root_source(|_| {
            let caller = CALLER.get();
            let low = caller.saturating_sub(ep9_platform::STACK_CLEAR_BYTES - 128);
            let mut at = low.max(ep9_platform::stack_pointer());
            // No register or stack slot of this function holds the pattern itself.
            const KEY: usize = 0x1111_1111_1111_1111;
            let key = black_box(KEY);
            let mut n = 0;
            while at < caller {
                // SAFETY: a word of the stack of this thread, between two live frames of it.
                let word = unsafe { ep9_platform::load_word(at) };
                n += usize::from(word ^ key == DIRT ^ KEY);
                at += 8;
            }
            LEFT.with_borrow_mut(|l| {
                if let Some(last) = l.last_mut() {
                    *last += n;
                }
            });
        });
        run(&mut iso, loop_script());
        let left = LEFT.take();
        assert_eq!(left.len(), POLLS.len());
        for (i, two) in left.chunks(2).enumerate() {
            let poll = POLLS[2 * i].0;
            assert!(
                two[0] > 0,
                "{poll}: the control finds no dirty word: {left:?}"
            );
            // A debug build has the frame of the poll itself above the clear, with its holes.
            let most = if cfg!(debug_assertions) {
                two[0] / 4 * 3
            } else {
                0
            };
            assert!(
                two[1] <= most,
                "{poll}: dirty words below the poll: {left:?}"
            );
        }
    });
}

/// The home space is the 32 bytes above the return address: they belong to the callee, so an old
/// word can stay there.
#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn the_home_space_is_clear() {
    /// # Safety
    /// `cx` is a live `Cx`.
    #[unsafe(naked)]
    unsafe extern "C" fn clear(cx: *mut NativeCx) -> u64 {
        interp::stack_clear::clear_then!(vm, home_words)
    }
    /// The bits of the four home words of its caller's call.
    #[unsafe(naked)]
    unsafe extern "C" fn home_words() -> u64 {
        core::arch::naked_asm!(
            "mov rax, qword ptr [rsp + 8]",
            "or rax, qword ptr [rsp + 16]",
            "or rax, qword ptr [rsp + 24]",
            "or rax, qword ptr [rsp + 32]",
            "ret",
        )
    }
    on_big_stack(|| {
        let mut iso = new(Dispatch::DEFAULT, 0);
        let cx: *mut interp::Cx = &raw mut *iso.cx;
        let home: usize;
        // SAFETY: a call of a C function with its home space; the block moves the stack pointer
        // back, and `clobber_abi` names what the call may change.
        unsafe {
            core::arch::asm!(
                "sub rsp, 32",
                "mov qword ptr [rsp], rax",
                "mov qword ptr [rsp + 8], rax",
                "mov qword ptr [rsp + 16], rax",
                "mov qword ptr [rsp + 24], rax",
                "call {clear}",
                "add rsp, 32",
                clear = sym clear,
                in("rcx") cx,
                inout("rax") DIRT => home,
                clobber_abi("C"),
            );
        }
        assert_eq!(home, 0, "{home:#x}");
    });
}

#[test]
fn a_poll_near_the_trigger_comes_sooner() {
    on_big_stack(|| {
        let mut iso = new(Dispatch::DEFAULT, 0);
        let poll = |iso: &mut Isolate| {
            iso.with_cx(|cx| {
                let cx = cx.inner();
                assert_ne!(interp::slow::interrupt(cx, core::ptr::null_mut()), 0);
                Ok(cx.budget)
            })
            .unwrap()
        };
        let full = interp::BUDGET;
        assert!(poll(&mut iso) >= full);
        // 3/5 of the budget in one period: the rest is spent after 2/3 of the next one.
        iso.with_cx(|cx| {
            let text = "z".repeat(PAD);
            for _ in 0..BUDGET / PAD * 3 / 5 {
                black_box(cx.new_string(&text)?);
            }
            Ok(())
        })
        .unwrap();
        let units = poll(&mut iso);
        assert!(
            (full / 2..full * 9 / 10).contains(&units),
            "{units} of {full}"
        );
        assert!(!iso.heap().gc_asked());
    });
}
