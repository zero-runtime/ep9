//! `Held::put_back` into a full slot (T1 PR 3). A hook takes the isolate's state 2 times: the
//! second take finds the slot empty and makes a new state with a chunk of its own. The hook
//! publishes code from the second state, puts it back, then puts back the first. The slot
//! keeps the second state (its code runs), and the first leaks (the `Drop for Held` rule): no
//! chunk goes back to the range while the isolate lives. The check is not a `debug_assert`, so
//! this test runs the same in debug and release. This binary has 1 test, so no other test
//! takes or gives back pages of the process range while it counts them.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

mod common;

use std::cell::{Cell, RefCell};
use std::ops::Range;

use common::hook::{F, run};
use common::{Env, word_stub};
use ep9_masm::finalize_jit;
use ep9_platform::CodeRange;
use ep9_tier::{CHUNK_LEN, Counts, Held};
use ep9_vm::tier::{FunctionRef, HotReason, TierCx, TierHooks, TierStart};
use ep9_vm::{ExecOptions, Isolate, IsolateConfig, Value};

/// What the hook saw.
#[derive(Debug)]
struct Seen {
    /// The chunks of the first and the second state.
    first: Range<usize>,
    second: Range<usize>,
    /// The published range (from the second state), or the error.
    result: Result<Range<usize>, String>,
    /// The free bytes of the process range after the 2 takes, and after the 2 put backs.
    free_after_takes: usize,
    free_after_puts: usize,
    /// The chunk and the counts of the state that a third take gets from the slot.
    slot_chunk: Range<usize>,
    slot_counts: Counts,
}

thread_local! {
    static DONE: Cell<bool> = const { Cell::new(false) };
    static SEEN: RefCell<Option<Seen>> = const { RefCell::new(None) };
}

static HOOKS: TierHooks = TierHooks {
    on_hot,
    on_osr: |_, _, _| 0,
    on_invalidate: |_, _| {},
};

fn on_hot(cx: &mut TierCx<'_>, f: FunctionRef<'_>, _reason: HotReason) {
    if f.function_id() != 1 || DONE.with(|d| d.replace(true)) {
        return;
    }
    let range = CodeRange::process().expect("the process code range");
    let first = Held::take(cx).expect("the first state");
    let mut second = Held::take(cx).expect("a second state: the slot is empty");
    let free_after_takes = range.free_bytes();
    let stub = word_stub(Value::int32(42).to_bits());
    let unwound = {
        let r = second
            .space()
            .reserve(stub.desc.text.len(), stub.unwind.clone())
            .expect("reserve");
        let env = Env {
            at: r.addr() as u64,
            stub: 0,
        };
        let code = finalize_jit(&stub.desc, &env).expect("finalize_jit");
        r.write(&code.text)
            .expect("write and close")
            .register_unwind()
            .expect("register the unwind info")
    };
    // SAFETY: the stub has the NativeEntry ABI: a leaf with no frame that ignores its 2
    // arguments and returns the bits of an int32 Value (the RuntimeTable rules: valid Value
    // bits, never 0); it returns another value than the bytecode of `f` (1), so a call tells
    // which tier ran it (`common::hook`). Its space is in the second state, which goes into
    // the slot below and drops with the isolate.
    let r = unsafe { ep9_tier::publish(unwound, cx, f, "ep9 t1 put_back test", |_, _| {}) };
    second.count(&r);
    let (first_chunk, second_chunk) = (
        first.code_space().chunk_range(),
        second.code_space().chunk_range(),
    );
    second.put_back(cx);
    // The slot is full: the first state is not put back; it leaks.
    first.put_back(cx);
    let free_after_puts = range.free_bytes();
    let third = Held::take(cx).expect("the state in the slot");
    let seen = Seen {
        first: first_chunk,
        second: second_chunk,
        result: r.map(|p| p.range()).map_err(|e| format!("{e:?}")),
        free_after_takes,
        free_after_puts,
        slot_chunk: third.code_space().chunk_range(),
        slot_counts: third.counts(),
    };
    third.put_back(cx);
    SEEN.with(|s| *s.borrow_mut() = Some(seen));
}

#[test]
fn a_put_back_into_a_full_slot_keeps_the_slot_state_and_leaks_the_other() {
    let range = CodeRange::process().expect("the process code range");
    let before = range.free_bytes();
    let exec = ExecOptions::jit().tier_hooks(&HOOKS, TierStart::FirstEntry);
    let mut iso = Isolate::new_with(IsolateConfig::default(), exec).expect("an isolate");
    let made = range.free_bytes();
    assert_eq!(run(&mut iso, F), Some(1), "the first call runs T0");
    let s = SEEN.with(RefCell::take).expect("the hook ran");
    let code = s.result.clone().expect("published");
    let (x, y) = (&s.first, &s.second);
    assert!(x.end <= y.start || y.end <= x.start, "{x:x?} {y:x?}");
    assert!(y.contains(&code.start) && y.contains(&(code.end - 1)));
    assert_eq!(
        s.free_after_takes,
        made - 2 * CHUNK_LEN,
        "2 takes made 2 states"
    );
    assert_eq!(
        s.free_after_puts, s.free_after_takes,
        "no chunk went back at the put back into a full slot"
    );
    assert_eq!(&s.slot_chunk, y, "the slot kept the state it held");
    assert_eq!(
        s.slot_counts,
        Counts {
            published: 1,
            refused: 0
        }
    );
    assert_eq!(range.free_bytes(), made - 2 * CHUNK_LEN, "after the hook");
    assert_eq!(
        run(&mut iso, "f();"),
        Some(42),
        "the code in the slot's state runs"
    );
    drop(iso);
    assert_eq!(
        range.free_bytes(),
        before - CHUNK_LEN,
        "the chunk of the slot's state is back; the leaked chunk is not"
    );
}
