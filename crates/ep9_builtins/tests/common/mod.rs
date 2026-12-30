//! Helpers for the builtin tests: run JS on an isolate with `ep9_builtins::TABLE` (compiled by
//! ep9_frontend) and collect what `print` wrote. Each test file that uses them says
//! `mod common;`.
//!
//! The GC-timing helpers (plan v10 rule 35, M5-P1 GC5; moved here from `weakref.rs`): a test
//! that asserts an object dies after a GC collects through [`scrub_and_collect`] (from Rust)
//! or [`scrub_then_collect`] (from a host function), so the conservative stack scan reads
//! zeros below the collection instead of the stale words of earlier frames, and holds no
//! struct with padding across the collection (a `GcStats` copy kept a dead shape alive on
//! windows-x64, 64efe18; read it only through [`conservative_roots`]). [`assert_dies`] then
//! tells a stale stack word ("kept by the conservative scan") from a real reference.
#![allow(dead_code)] // each test file uses a part

use std::cell::{Cell, RefCell};
use std::hint::black_box;
use std::io::Write;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ep9_bytecode::EvalContext;
use ep9_frontend::{
    CodegenError, CompileError, CompileOptions, LazyCompiled, LazyEval, LazyMode, SourceOpts,
    Strictness,
};
use ep9_heap::HeapConfig;
use ep9_vm::tier::{TierHooks, TierStart};
use ep9_vm::{
    Args, CompileFailure, Cx, ExecOptions, Isolate, IsolateConfig, JsResult, LazyCompileResult,
    LazyEvalHooks, LazyUnit, Local, Preset,
};

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The mode of [`in_lazy_mode`] on this thread.
    static LAZY_MODE: Cell<Option<LazyEval>> = const { Cell::new(None) };
}

/// `print(...args)`: ToString of each argument, joined by a space.
fn print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = Vec::new();
    for v in args.iter() {
        parts.push(cx.to_rust_string(v)?);
    }
    OUT.with(|o| o.borrow_mut().push(parts.join(" ")));
    Ok(Local::undefined())
}

/// A new isolate with `ep9_builtins::TABLE` and `print`. `stress`: a collection before every
/// allocation, then the heap verifier.
pub fn isolate(stress: bool) -> Isolate {
    isolate_with(stress, ExecOptions::default())
}

/// [`isolate`] with these execution options.
fn isolate_with(stress: bool, exec: ExecOptions) -> Isolate {
    let config = IsolateConfig {
        heap: HeapConfig {
            gc_stress: u32::from(stress),
            verify_after_gc: stress,
            ..HeapConfig::default()
        },
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    iso.register_host_function("print", 1, print);
    iso
}

/// Whether this file is a module of `tests/lazy_force.rs`, which runs the test files that call
/// [`lazy_default`] once more, with `LazyEval::Force`: as its own target (`lazy_force::..`) and
/// as a module of `tests/all_serial.rs` (`all_serial::lazy_force::..`).
fn in_lazy_force() -> bool {
    module_path!().split("::").any(|m| m == "lazy_force")
}

/// Sets the lazy compiler hooks (A1 EVAL-LAZY) of [`in_lazy_mode`]'s mode; with none, of
/// `LazyEval::DEFAULT`, as each ep9 host does (in `tests/lazy_force.rs`: of
/// `LazyEval::Force`). Call it right after `Isolate::new`.
///
/// The texts of these tests are short, and `LazyEval::On` takes only texts of
/// `LazyEval::MIN_TEXT` bytes or more, so the hook of `on` adds spaces at their end (as
/// `tests/eval_lazy.rs`, which also tests the limit).
pub fn lazy_default(iso: &mut Isolate) {
    static ON: LazyEvalHooks = LazyEvalHooks {
        compile_eval: |source, ctx| {
            let text = format!("{source}{}", " ".repeat(LazyEval::MIN_TEXT));
            lazy_eval(&text, ctx, LazyMode::Auto)
        },
        compile_function: None,
        compile_one: Some(ep9_frontend::compile_one),
        release: Some(ep9_frontend::release_kept),
        thread_stack: Some(ep9_frontend::run_small_jobs_here),
    };
    static FORCE: LazyEvalHooks = LazyEvalHooks {
        compile_eval: |source, ctx| lazy_eval(source, ctx, LazyMode::Force),
        compile_function: Some(|kind, params, body| {
            let o = CompileOptions::default();
            let mode = LazyMode::Force;
            lazy_unit(ep9_frontend::compile_function_ctor_lazy(
                kind, params, body, o, mode,
            ))
        }),
        compile_one: Some(ep9_frontend::compile_one),
        release: Some(ep9_frontend::release_kept),
        thread_stack: Some(ep9_frontend::run_small_jobs_here),
    };
    let default = if in_lazy_force() {
        LazyEval::Force
    } else {
        LazyEval::DEFAULT
    };
    let mode = LAZY_MODE.get().unwrap_or(default);
    if mode != LazyEval::Off {
        guard_the_process();
    }
    iso.set_lazy_eval_hooks(match mode {
        LazyEval::Off => None,
        LazyEval::On => Some(&ON),
        LazyEval::Force => Some(&FORCE),
    });
}

/// Runs `f` with the lazy mode `mode` for each isolate that [`lazy_default`] sets up on this
/// thread.
pub fn in_lazy_mode<T>(mode: LazyEval, f: impl FnOnce() -> T) -> T {
    let old = LAZY_MODE.replace(Some(mode));
    let r = f();
    LAZY_MODE.set(old);
    r
}

/// The time guard of a test process with lazy hooks (`tests/lazy_force.rs`, and the tests of
/// [`in_lazy_mode`]): a fault of the lazy path must not hang its tests, and the test files have no
/// guard of their own. It ends the process 30 minutes after the last isolate with such hooks was
/// made, 2 hours after it in a debug build. Not a time bound: with no optimization `tests/all.rs`
/// takes more than 30 minutes, and so do the tests of `tests/all_serial.rs` after `lazy_force`.
fn guard_the_process() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    const MINUTES: u64 = if cfg!(debug_assertions) { 120 } else { 30 };
    const LIMIT: Duration = Duration::from_secs(MINUTES * 60);
    let last = || LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if last().replace(Instant::now()).is_some() {
        return;
    }
    std::thread::spawn(move || {
        loop {
            let at = last().expect("the guard starts with the first isolate");
            match LIMIT.checked_sub(at.elapsed()) {
                Some(left) if !left.is_zero() => std::thread::sleep(left),
                _ => break,
            }
        }
        // Not `eprintln!`: the test harness would keep the text, and the abort lose it.
        let text = format!("the {MINUTES} min guard of the lazy tests ended the test process");
        let _ = writeln!(std::io::stderr(), "{text}");
        std::process::abort();
    });
}

fn lazy_eval(source: &str, ctx: &EvalContext, mode: LazyMode) -> LazyCompileResult {
    let o = CompileOptions::default();
    lazy_unit(ep9_frontend::compile_eval_lazy(source, ctx, o, mode))
}

fn lazy_unit(r: Result<LazyCompiled, CodegenError>) -> LazyCompileResult {
    match r {
        Ok(c) => Ok(LazyUnit {
            unit: c.unit,
            lazy: c.lazy,
        }),
        Err(CodegenError::Compile(CompileError::Syntax(errors))) => {
            Err(CompileFailure::Syntax(errors.first().message.clone()))
        }
        Err(CodegenError::Compile(CompileError::Range(r))) => Err(CompileFailure::Range(r.message)),
        Err(CodegenError::Unsupported(u)) => {
            Err(CompileFailure::Unsupported(u.feature.to_string()))
        }
        Err(CodegenError::Limit(m)) => Err(CompileFailure::Range(m)),
        Err(CodegenError::Internal(m)) => Err(CompileFailure::Internal(m)),
    }
}

/// Runs the sloppy script `src` on a fresh isolate: the printed lines, or the uncaught
/// exception as "Name: message". Then collects and verifies the heap.
pub fn run(src: &str, stress: bool) -> Result<Vec<String>, String> {
    run_on(&mut isolate(stress), src)
}

/// [`run`] in an isolate that makes machine code for each RegExp program at its first exec (RX2).
/// The tier table compiles no function, so T0 runs the JS. The second value: how many programs got
/// machine code. `None` in a build with no jit.
///
/// # Panics
///
/// In a jit build without the ep9_vm feature `rx2`: it would test the interpreter a second time.
pub fn run_rx2(src: &'static str) -> Option<(Result<Vec<String>, String>, u32)> {
    static NO_TIER: TierHooks = TierHooks {
        on_hot: |_, _, _| {},
        on_osr: |_, _, _| 0,
        on_invalidate: |_, _| {},
    };
    if !Preset::JIT.available() {
        return None;
    }
    let exec = ExecOptions::jit().tier_hooks(&NO_TIER, TierStart::FirstEntry);
    Some(on_big_stack(move || {
        let mut iso = isolate_with(false, exec);
        let lines = run_on(&mut iso, src);
        let made = ep9_vm::regexp_code_made(&iso);
        let made = made.expect("with ep9_vm/jit these tests need the feature ep9_vm/rx2 too");
        (lines, made)
    }))
}

/// [`run`] on this fresh isolate.
fn run_on(iso: &mut Isolate, src: &str) -> Result<Vec<String>, String> {
    let unit = ep9_frontend::compile(
        src,
        SourceOpts::script(Strictness::Sloppy),
        CompileOptions::default(),
    )
    .map_err(|e| format!("compile error: {e:?}"))?;
    OUT.with(|o| o.borrow_mut().clear());
    let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "test.js").map(|_| ()));
    let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
    iso.collect_garbage();
    iso.verify_heap().expect("a valid heap");
    r.map(|_| out).map_err(|e| e.message)
}

/// The global binding `name` as text (`Cx::global_binding`, then `Cx::display`): `None` if
/// there is none. Panics if the read throws.
pub fn global_text(iso: &mut Isolate, name: &str) -> Option<String> {
    iso.with_cx(|cx| Ok(cx.global_binding(name)?.map(|v| cx.display(v))))
        .expect("the read does not throw")
}

/// `run` with and without GC stress; both must agree. Runs on a thread with a big stack
/// (debug builds have no tail calls).
pub fn run_both(src: &'static str) -> Result<Vec<String>, String> {
    let a = on_big_stack(move || run(src, false));
    let b = on_big_stack(move || run(src, true));
    assert_eq!(a, b, "GC stress changed the result of {src:?}");
    a
}

pub fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(f)
        .expect("a thread")
        .join()
        .expect("no panic")
}

/// Zeroes 512 KiB of stack below the caller's frame. The caller's next call (a collection)
/// then has zeros under its frames, where the conservative scan reads. A call of its own
/// (fixer E, M4-P4): with the zeroed array in the caller's frame, the collection's frames lay
/// below the array, on the stale words of a script's frames (a debug match loop takes about
/// 200 KiB of stack, so a script run below a 64 KiB pad reaches past a 256 KiB array), and a
/// slot that those frames leave unwritten could hold a dead target's address (linux-x64
/// debug, CI run 40564429974).
#[inline(never)]
pub fn scrub_below() {
    let mut words = [0usize; 1 << 16];
    black_box(&mut words);
}

/// A collection after a stack scrub, from Rust: [`scrub_below`] zeroes the stack below this
/// frame, the collection runs from here (its frames, `Isolate::collect_garbage` down to the
/// spill trampoline, lie on zeros), then a second scrub wipes the collection's own frames.
/// The collection's deeper frames (the work after the scan) leave the addresses of live
/// cells, and a slot that a later live frame leaves unwritten keeps such a word for that
/// frame's own collections: without the second scrub a chain target's one-past-end address
/// stopped the 30-link weakref chain after 2 links (mac a64 debug, `EP9_HASH_SEED` 59;
/// verifier E, V-E1; 4941d6a).
///
/// Inlined (rule 35: the scrubs run in the caller's own frame), so the zeros also lie under
/// the frame of [`collect_isolate`]. An out-of-line helper's own frame is not under its own
/// scrub, and a slot that it never writes (on Win64 the home space it gives its callees) keeps
/// what the last call at that depth left there (ep9_vm `tests/ordered_table.rs` `collect`:
/// CI run 40733504045).
#[inline(always)]
pub fn scrub_and_collect(i: &mut Isolate) {
    scrub_below();
    collect_isolate(i);
    scrub_below();
}

/// A full collection, out of line, so that its frames lie on the zeros of the caller's scrub.
#[inline(never)]
fn collect_isolate(i: &mut Isolate) {
    i.collect_garbage();
}

/// A collection after a stack scrub, from inside a host function ([`scrub_and_collect`] from
/// Rust): the scrub is a call of its own, so the collection's frames lie on its zeros. Inlined,
/// as [`scrub_and_collect`]: the scrub runs in the host function's frame, so its zeros lie
/// under the frame of [`collect_now`] too.
#[inline(always)]
pub fn scrub_then_collect(cx: &mut Cx<'_>) {
    scrub_below();
    collect_now(cx);
}

#[inline(never)]
fn collect_now(cx: &mut Cx<'_>) {
    cx.collect_garbage();
}

/// The number of cells that the last collection's conservative stack scan marked first
/// (`GcStats::last_conservative_roots`). The `GcStats` copy (7 padding bytes after
/// `last_minor`, 64efe18) lives only in this frame, which the next scrub zeroes.
#[inline(never)]
pub fn conservative_roots(i: &Isolate) -> usize {
    i.gc_stats().last_conservative_roots
}

/// Rule 35's check of "this object dies at the next GC": a scrubbed collection
/// ([`scrub_and_collect`]), then `dead`. If the object is still alive, a second scrubbed
/// collection from a fresh frame tells the two causes apart, and the test fails with a text
/// that names the cause:
/// - dead after the second collection: "kept by the conservative scan" (a stale stack word
///   kept it one more cycle, `crates/ep9_heap/src/css.rs` module doc: the test's frames, not
///   the engine, are at fault; scrub in the test's own frame before and after the collection,
///   and make targets in Rust or in a frame that has returned);
/// - still alive: "still alive" (a real reference keeps it).
///
/// `dead` must neither keep the object alive nor let it go: no `WeakRef.prototype.deref` (it
/// adds the target to the kept list) and no microtask checkpoint (it clears the kept list).
/// A FinalizationRegistry callback is the usual probe: `dead` runs
/// `Cx::cleanup_finalization_registries` and reads what the callback logged.
///
/// Inlined, as [`scrub_and_collect`] (rule 35): both collections scrub in the test's own
/// frame, so no slot of an out-of-line helper frame that the test's earlier calls left stale
/// lies over the collection (CI run 40733504045, Win64 home space). `dead` runs out of line
/// ([`is_dead`]), so its reads leave no cell address in the test's frame.
#[inline(always)]
pub fn assert_dies(i: &mut Isolate, what: &str, mut dead: impl FnMut(&mut Isolate) -> bool) {
    scrub_and_collect(i);
    let roots = conservative_roots(i);
    if is_dead(i, &mut dead) {
        return;
    }
    scrub_and_collect(i);
    if is_dead(i, &mut dead) {
        panic!(
            "{what}: kept by the conservative scan for one more GC ({roots} conservative roots \
             in that GC): a stale stack word, not a reference (plan rule 35)"
        );
    }
    panic!("{what}: still alive after two scrubbed collections: a reference keeps it");
}

/// `dead(i)`, out of line (see [`assert_dies`]).
#[inline(never)]
fn is_dead(i: &mut Isolate, dead: &mut impl FnMut(&mut Isolate) -> bool) -> bool {
    dead(i)
}
