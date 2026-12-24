//! Multi-chunk `IsolateTier` accounting against `CodeRange::process()`:
//!
//! - Normal isolate drop returns **all** committed chunks (regular and oversized) to
//!   `CodeRange::process().free_bytes()`.
//! - A hook panic unwind leaks **all** committed chunks so no dispatch slot can dangle.
//!
//! Tests in this binary serialize on `LOCK` so `CodeRange::process().free_bytes()` sees no
//! concurrent allocation from another test in the same process.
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
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

use common::hook::run;
use common::{Env, NullSink, call, const_stub, word_stub};
use ep9_masm::finalize_jit;
use ep9_platform::{CodeRange, page_size};
use ep9_tier::{CHUNK_LEN, Held, ISOLATE_CODE_CAP, IsolateTier};
use ep9_vm::tier::{FunctionRef, HotReason, TierCx, TierHooks, TierStart, TierState};
use ep9_vm::{ExecOptions, Isolate, IsolateConfig, Value};

static LOCK: Mutex<()> = Mutex::new(());

const MULTI_PANIC: &str = "planned panic after growing across multiple chunks";

thread_local! {
    /// `(function_id -> return_int32)` planned for the next offers.
    static VALUES: RefCell<Vec<(u32, i32)>> = const { RefCell::new(Vec::new()) };
    /// Function id on which to panic before `Held::take`.
    static PANIC_ON: Cell<Option<u32>> = const { Cell::new(None) };
    /// Published ranges and chunk ranges observed by the hook.
    static PUBLISHED: RefCell<Vec<(u32, Range<usize>)>> = const { RefCell::new(Vec::new()) };
    static CHUNKS: RefCell<Vec<Range<usize>>> = const { RefCell::new(Vec::new()) };
}

static HOOKS: TierHooks = TierHooks {
    on_hot,
    on_osr: |_, _, _| 0,
    on_invalidate: |_, _| {},
};

/// Fills all remaining room of `space` so the next `IsolateTier::reserve` must grow to a
/// fresh chunk.
fn fill_space(space: &mut ep9_tier::CodeSpace, stub: &common::Stub) {
    let mut step = space.capacity();
    while step > 0 {
        while space.reserve(step, stub.unwind.clone()).is_ok() {}
        step /= 2;
    }
}

/// Fills all remaining room of the active `CodeSpace` so the next `Held::reserve` must grow
/// to a fresh chunk.
fn fill_active_chunk(held: &mut Held, stub: &common::Stub) {
    fill_space(held.space(), stub);
}

fn on_hot(cx: &mut TierCx<'_>, f: FunctionRef<'_>, _reason: HotReason) {
    if PANIC_ON.get() == Some(f.function_id()) {
        PANIC_ON.set(None);
        std::panic::panic_any(MULTI_PANIC);
    }
    if f.tier().state() != TierState::Idle {
        return;
    }
    let val = VALUES.with(|v| {
        let mut v = v.borrow_mut();
        v.iter()
            .position(|&(id, _)| id == f.function_id())
            .map(|i| v.remove(i).1)
    });
    let Some(val) = val else {
        return;
    };
    let mut held = Held::take(cx).expect("tier state");
    let stub = word_stub(Value::int32(val).to_bits());
    let unwound = {
        let r = held
            .reserve(stub.desc.text.len(), stub.unwind.clone())
            .expect("reserve across chunks");
        let env = Env {
            at: r.addr() as u64,
            stub: 0,
        };
        let code = finalize_jit(&stub.desc, &env).expect("finalize_jit");
        r.write(&code.text)
            .expect("write and close")
            .register_unwind()
            .expect("register unwind")
    };
    // SAFETY: `stub` is a leaf `NativeEntry` returning a valid int32 Value; its space lives in
    // `held`, which is put back into the isolate's tier slot below.
    let published = unsafe { ep9_tier::publish(unwound, cx, f, "ep9 t1 multi-chunk", |_, _| {}) }
        .expect("publish");
    held.count(&Ok(published.clone()));
    // Fill the active chunk so the next planned function forces a fresh chunk allocation.
    fill_active_chunk(&mut held, &stub);
    let chunks: Vec<_> = held.spaces().iter().map(|s| s.chunk_range()).collect();
    CHUNKS.with(|c| *c.borrow_mut() = chunks);
    PUBLISHED.with(|p| p.borrow_mut().push((f.function_id(), published.range())));
    held.put_back(cx);
}

#[test]
fn multi_chunk_drop_returns_all_chunks_to_process_range() {
    let _l = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let range = CodeRange::process().expect("process code range");
    let before = range.free_bytes();

    let exec = ExecOptions::jit().tier_hooks(&HOOKS, TierStart::FirstEntry);
    let mut iso = Isolate::new_with(IsolateConfig::default(), exec).expect("an isolate");
    let made = range.free_bytes();

    // f1 (id 1), f2 (id 2), f3 (id 3): each forces a new chunk so they land in chunks 0, 1, 2.
    VALUES.with(|v| *v.borrow_mut() = vec![(1, 11), (2, 22), (3, 33)]);
    PANIC_ON.set(None);
    PUBLISHED.with(|p| p.borrow_mut().clear());
    CHUNKS.with(|c| c.borrow_mut().clear());

    let defs = "function f1() { return 1; }\n\
                function f2() { return 2; }\n\
                function f3() { return 3; }\n\
                f1() + f2() + f3();";
    assert_eq!(run(&mut iso, defs), Some(6), "first calls run T0");

    let chunks = CHUNKS.with(|c| c.borrow().clone());
    let pubs = PUBLISHED.with(|p| p.borrow().clone());
    assert_eq!(chunks.len(), 3, "grew across 3 chunks: {chunks:x?}");
    assert_eq!(pubs.len(), 3, "published 3 stubs: {pubs:x?}");
    for i in 0..3 {
        assert_eq!(chunks[i].len(), CHUNK_LEN);
        let code = &pubs[i].1;
        assert!(
            chunks[i].contains(&code.start) && chunks[i].contains(&(code.end - 1)),
            "stub {i} ({code:x?}) must lie in chunk {i} ({:x?})",
            chunks[i]
        );
    }
    assert_eq!(
        range.free_bytes(),
        made - 3 * CHUNK_LEN,
        "all 3 chunks are charged to the process code range"
    );

    // Calling all three executes compiled stubs from chunk 0, chunk 1, and chunk 2.
    assert_eq!(run(&mut iso, "f1() + f2() + f3();"), Some(66));

    // Dropping the isolate returns ALL 3 chunks to `CodeRange::process()`.
    drop(iso);
    assert_eq!(
        range.free_bytes(),
        before,
        "normal drop must return all 3 chunks to the process code range"
    );

    // Also verify an oversized chunk (> CHUNK_LEN) returns all its pages on normal drop.
    let mut tier = IsolateTier::new().expect("tier");
    assert_eq!(tier.cap(), ISOLATE_CODE_CAP);
    let stub = word_stub(Value::int32(9).to_bits());
    let big_len = CHUNK_LEN + 1;
    let r = tier
        .reserve(big_len, stub.unwind)
        .expect("oversized reserve");
    let big_addr = r.addr();
    drop(r);
    let expected_committed = tier.committed();
    assert_eq!(tier.spaces().len(), 2);
    assert!(expected_committed >= 2 * CHUNK_LEN + page_size());
    assert!(tier.spaces()[1].chunk_range().contains(&big_addr));
    assert_eq!(range.free_bytes(), before - expected_committed);
    drop(tier);
    assert_eq!(
        range.free_bytes(),
        before,
        "dropping tier with oversized chunk must return all pages"
    );
}

#[test]
fn multi_chunk_hook_panic_leaks_all_chunks() {
    let _l = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let range = CodeRange::process().expect("process code range");
    let exec = ExecOptions::jit().tier_hooks(&HOOKS, TierStart::FirstEntry);
    let mut iso = Isolate::new_with(IsolateConfig::default(), exec).expect("an isolate");
    let made = range.free_bytes();

    // Grow across 2 chunks (chunk 0 for f1, chunk 1 for f2), then panic on f3 before Held::take.
    VALUES.with(|v| *v.borrow_mut() = vec![(1, 11), (2, 22)]);
    PANIC_ON.set(None);
    PUBLISHED.with(|p| p.borrow_mut().clear());
    CHUNKS.with(|c| c.borrow_mut().clear());

    assert_eq!(
        run(
            &mut iso,
            "function f1() { return 1; } function f2() { return 2; } f1() + f2();"
        ),
        Some(3)
    );
    assert_eq!(CHUNKS.with(|c| c.borrow().len()), 2);
    let held_free = range.free_bytes();
    assert_eq!(held_free, made - 2 * CHUNK_LEN, "2 chunks committed");
    assert_eq!(run(&mut iso, "f1() + f2();"), Some(33));

    // New script: function id 1 is `f3`, so the hook panics before `Held::take` while the VM
    // holds `IsolateTier` out of the slot and unwinds.
    PANIC_ON.set(Some(1));
    let r = catch_unwind(AssertUnwindSafe(|| {
        run(&mut iso, "function f3() { return 3; } f3();")
    }));
    let payload = r.expect_err("hook panics");
    assert_eq!(payload.downcast_ref::<&str>(), Some(&MULTI_PANIC));
    assert_eq!(
        range.free_bytes(),
        held_free,
        "panic unwind must leak all chunks, not free chunk 0 or chunk 1"
    );
    // Panicked mid-call: do not use or drop the isolate (as in `tests/hook_panic.rs`).
    std::mem::forget(iso);
}

#[test]
fn pending_reserve_rollback_returns_oversized_chunk_to_process_range() {
    let _l = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let range = CodeRange::process().expect("process code range");
    let before = range.free_bytes();

    let mut tier = IsolateTier::new().expect("tier");
    assert_eq!(range.free_bytes(), before - CHUNK_LEN);

    let stub = const_stub(7);
    // Leave 64 bytes of headroom for Windows UNWIND_INFO bytes so `min_chunk_len == 3 * CHUNK_LEN`.
    let oversized = 3 * CHUNK_LEN - 64;
    let pending = tier
        .reserve_pending(oversized, stub.unwind.clone())
        .expect("oversized pending reserve");
    assert_eq!(
        range.free_bytes(),
        before - 4 * CHUNK_LEN,
        "oversized chunk is taken from the process range while pending"
    );
    // Cancelling (as on failed finalization) immediately returns the oversized chunk while the
    // isolate tier is still alive.
    pending.cancel();
    assert_eq!(tier.spaces().len(), 1);
    assert_eq!(tier.committed(), CHUNK_LEN);
    assert_eq!(
        range.free_bytes(),
        before - CHUNK_LEN,
        "cancelled oversized chunk must immediately return to the process range"
    );

    drop(tier);
    assert_eq!(range.free_bytes(), before);
}

#[test]
fn growth_falls_back_to_minimum_chunk_when_process_range_is_tight() {
    let _l = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let range = CodeRange::process().expect("process code range");
    let ps = page_size();
    let before = range.free_bytes();

    let mut tier = IsolateTier::new().expect("tier");
    let stub = const_stub(13);
    fill_space(tier.space(), &stub);

    // Drain the process code range down to `2 * ps` (< CHUNK_LEN), leaving no 512 KiB run.
    let leave = 2 * ps;
    assert!(leave < CHUNK_LEN);
    let mut drains = Vec::new();
    let mut step = range.free_bytes().saturating_sub(leave);
    step -= step % ps;
    while range.free_bytes() > leave && step >= ps {
        let excess = range.free_bytes() - leave;
        let req = step.min(excess - (excess % ps));
        if req >= ps
            && let Ok(c) = range.alloc(req)
        {
            drains.push(c);
        } else {
            step = (step / 2) - ((step / 2) % ps);
        }
    }
    assert_eq!(range.free_bytes(), leave);
    assert_eq!(
        range.alloc(CHUNK_LEN).unwrap_err().kind(),
        std::io::ErrorKind::OutOfMemory,
        "512 KiB chunk must not fit while range is tight"
    );

    // Growth must fall back to the page-aligned minimum (`ps`) and succeed.
    let pending = tier
        .reserve_pending(stub.desc.text.len(), stub.unwind.clone())
        .expect("growth must fall back to page-aligned minimum");
    let code = finalize_jit(
        &stub.desc,
        &Env {
            at: pending.addr() as u64,
            stub: 0,
        },
    )
    .expect("finalize");
    let published = pending
        .write(&code.text)
        .expect("write")
        .register_unwind()
        .expect("unwind")
        .publish(&mut NullSink, "tight-fallback")
        .expect("publish");
    assert_eq!(tier.spaces().len(), 2);
    assert_eq!(tier.spaces()[1].capacity(), ps);
    assert_eq!(tier.committed(), CHUNK_LEN + ps);
    assert_eq!(range.free_bytes(), leave - ps);
    // SAFETY: `published` is a valid published constant stub; `tier` is alive.
    assert_eq!(unsafe { call(published.entry(), std::ptr::null(), 0) }, 13);

    drop(tier);
    drop(drains);
    assert_eq!(range.free_bytes(), before);
}
