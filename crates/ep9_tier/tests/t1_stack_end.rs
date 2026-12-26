//! The slots past the end of the VM stack that a call site of T1 text writes (`VmStack::SITE_ROOM` of
//! `ep9_vm`). The text writes the arguments of a call right above the registers of the caller, before
//! entry 26 tests the size of the new frame. So the call with the most arguments (255), from a frame that
//! ends exactly at the end of the VM stack, writes the most slots past it.
//!
//! The allocator of this test program puts the VM stack in front of a page that no code can write:
//!
//! ```text
//!   [ the slots of the stack ............ ] end [ `open` slots past it ][ the protected page ]
//!     start(..) | down | down | .. | down ]     [ 255 arguments ][ this ]
//! ```
//!
//! | Test | It shows |
//! |---|---|
//! | `a_call_at_the_end_of_the_stack_stays_in_the_allocation` | with all slots of the allocation open, each kind of call ends with a RangeError, and the process lives |
//! | `one_slot_less_is_a_fault` | with exactly the slots of the call open too: 255, and 1 more for the receiver of a call that the assembly leaves to Rust (`f.apply` with a list of 255: 1 more again); with 1 slot less the process dies at the store, so the program reaches the exact end, and a site that writes 1 slot too many is seen |
//!
//! Each run is a child process. Not Windows: the VM refuses form T there (`native::form_ok`). Nothing in a
//! build with no optimization, which has no threaded dispatch.
#![cfg(all(
    feature = "jit",
    unix,
    any(target_arch = "aarch64", target_arch = "x86_64")
))]

#[allow(dead_code)]
#[path = "common/t1.rs"]
mod t1;

use std::alloc::{GlobalAlloc, Layout, System};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use ep9_baseline::Control;
use ep9_vm::tier::TierStart;
use ep9_vm::{Args, Cx, Dispatch, ExecOptions, Isolate, IsolateConfig, JsResult, Local};
use t1::{Plan, plan, seen, sibling_is_a_tail_call};

/// The slots of the VM stack of a run: a number that no other allocation has.
const SLOTS: usize = 3001;
/// More slots than the VM adds to them.
const MOST_PAST: usize = 600;

/// The system allocator, but for 1 allocation of a run: the VM stack.
struct Fenced;

/// The open slots past the end of the next VM stack, plus 1; `usize::MAX`: all of the allocation. 0: the
/// system allocator takes it.
static OPEN: AtomicUsize = AtomicUsize::new(0);
/// The address of the VM stack that this allocator made, or 0.
static STACK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every request goes to `System` as it came, but for 1 that `fenced` answers with zeroed memory of
// its own, which is never given back. A child may ask for less than the size of the request: a write into
// the rest is a fault, and that is what the test looks for.
unsafe impl GlobalAlloc for Fenced {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the contract of the caller.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let slots = layout.size() / 8;
        if (SLOTS..SLOTS + MOST_PAST).contains(&slots) && layout.align() == 8 {
            let open = OPEN.swap(0, Relaxed);
            if open != 0 {
                return fenced((open - 1).min(slots - SLOTS));
            }
        }
        // SAFETY: the contract of the caller.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if ptr.addr() != STACK.load(Relaxed) {
            // SAFETY: the contract of the caller: `System` made it.
            unsafe { System.dealloc(ptr, layout) }
        }
    }
}

#[global_allocator]
static ALLOC: Fenced = Fenced;

/// Zeroed memory for the `SLOTS` slots of a VM stack and `open` more, right before a page with no access.
fn fenced(open: usize) -> *mut u8 {
    // SAFETY: plain system calls. The mapping is new, and the protected page is its last one.
    unsafe {
        let page = libc::sysconf(libc::_SC_PAGESIZE) as usize;
        let len = 8 * (SLOTS + open);
        let all = len.next_multiple_of(page) + page;
        let (rw, private) = (
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANON,
        );
        let map = libc::mmap(core::ptr::null_mut(), all, rw, private, -1, 0);
        if map == libc::MAP_FAILED {
            return core::ptr::null_mut();
        }
        let fence = map.cast::<u8>().add(all - page);
        if libc::mprotect(fence.cast(), page, libc::PROT_NONE) != 0 {
            return core::ptr::null_mut();
        }
        let stack = fence.sub(len);
        STACK.store(stack.addr(), Relaxed);
        stack
    }
}

/// A kind of call: its name, the call of 255 arguments `@`, and the slots past the end that it writes.
const KINDS: [(&str, &str, usize); 19] = [
    ("a callee with T1 code", "f(@)", 255),
    ("a method", "o.f(@)", 255),
    ("a callee in T0", "t0(@)", 255),
    ("a missing argument", "more(@)", 255),
    ("a host function", "host(@)", 256),
    ("f.call", "f.call(@)", 256),
    ("a bound function", "bnd(@)", 255),
    ("a bound function with arguments", "bnd3(@)", 256),
    ("a bound host function", "bh(@)", 256),
    // The bound arguments do not fit: Rust tests that before it writes them.
    ("a bound function with 300 arguments", "bnd300(@)", 256),
    ("a bound host function with 300 arguments", "bh300(@)", 256),
    ("f.call of a callee in T0", "t0.call(@)", 256),
    ("f.call with missing arguments", "more.call(@)", 256),
    ("f.call of a host function", "host.call(@)", 256),
    ("a bound call of a host function", "uncurried(@)", 256),
    // The elements of the list, the receiver, and the word that entry 26 leaves for its own second run.
    ("f.apply", "f.apply(1, l255)", 257),
    ("f.apply of a host function", "host.apply(1, l255)", 256),
    // The site has no room for these lists: the 2 arguments of `apply` and the receiver.
    ("f.apply with a longer list", "f.apply(1, l300)", 3),
    (
        "f.apply with a longer arguments object",
        "f.apply(1, a300)",
        3,
    ),
];

/// The program of `call`. `down` calls itself until the stack ends, and makes the call at each level.
/// `start` gets 0 to 319 arguments: each one moves the frames of `down` by 1 slot, and a frame of `down` is
/// shorter than that, so 1 of them ends at each slot, also at the last one.
fn program(call: &str) -> String {
    let args = |n: usize| (0..n).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    let formals = (0..256)
        .map(|i| format!("p{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let call = call.replace('@', &args(255));
    let (list, longer) = (args(255), args(300));
    format!(
        "'use strict';
        let overflows = 0;
        function t0() {{ return 1; }}
        function f() {{ return 1; }}
        function more({formals}) {{ return p255 === undefined ? 1 : p255; }}
        const o = {{ f }}, bnd = f.bind(1), bnd3 = f.bind(1, 2, 3), bh = host.bind(1);
        const uncurried = Function.prototype.call.bind(host), l255 = [{list}], l300 = [{longer}];
        const bnd300 = f.bind(1, ...l300), bh300 = host.bind(1, ...l300);
        const a300 = (function () {{ return arguments; }})({longer});
        function down(n) {{
          try {{ {call}; }} catch (e) {{ if (!(e instanceof RangeError)) throw e; overflows = overflows + 1; }}
          return down(n + 1) + 1;
        }}
        function start() {{ return down(0); }}
        let list = [];
        for (let k = 0; k < 320; k = k + 1) {{
          try {{ start(...list); overflows = -1e6; }} catch (e) {{ if (!(e instanceof RangeError)) throw e; }}
          list[k] = k;
        }}
        overflows;"
    )
}

fn host<'s>(_: &mut Cx<'s>, this: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    Ok(this)
}

const RUN: &str = "EP9_T1_STACK_END";

/// The child: runs `kind` with `open` slots past the end.
#[test]
fn child_run() {
    let Ok(what) = std::env::var(RUN) else {
        return;
    };
    let (kind, open) = what.split_once(' ').expect("kind and slots");
    let (name, call, _) = KINDS[kind.parse::<usize>().expect("a kind")];
    let open: usize = open.parse().expect("slots");
    let src = program(call);
    let unit = ep9_frontend::compile_script_with_completion(&src, ep9_frontend::Strictness::Sloppy)
        .expect("the program compiles");
    // `t0` is the first function after the script.
    plan(Some(Plan {
        control: Control::Threaded,
        count: false,
        skip: Some(1),
        ..Plan::default()
    }));
    let config = IsolateConfig {
        vm_stack_slots: SLOTS,
        builtins: Some(&ep9_builtins::TABLE),
        dispatch: Dispatch::Sibling,
        ..IsolateConfig::default()
    };
    let exec = ExecOptions::jit().tier_hooks(&t1::HOOKS, TierStart::FirstEntry);
    OPEN.store(open.saturating_add(1), Relaxed);
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    assert!(
        OPEN.load(Relaxed) == 0 && STACK.load(Relaxed) != 0,
        "this allocator made the stack"
    );
    iso.register_host_function("host", 0, host);
    let r = iso
        .with_cx(|cx| cx.run_script(unit, "t.js").map(|v| v.as_int32()))
        .map_err(|e| e.message);
    let compiled = seen().iter().filter(|s| s.result.is_ok()).count();
    println!("child: {name}, {open} slots: {r:?}, {compiled} functions with T1 code");
    // The call at the last level of each `start` has no room for its frame.
    assert!(matches!(r, Ok(Some(n)) if n >= 300), "{r:?}");
    // The script, `start`, `down`, and the callee if it is one of T1.
    assert!(compiled >= 3, "{compiled}");
}

fn child(kind: usize, open: usize) -> Output {
    Command::new(std::env::current_exe().expect("this program"))
        .args(["child_run", "--exact", "--nocapture", "--test-threads=1"])
        .env(RUN, format!("{kind} {open}"))
        .output()
        .expect("a child process")
}

fn passes(kind: usize, open: usize) {
    let out = child(kind, open);
    let text = String::from_utf8_lossy(&out.stdout);
    println!("{text}");
    assert!(
        out.status.success() && text.contains("child: "),
        "{}, {open} slots: {:?} {text} {}",
        KINDS[kind].0,
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_call_at_the_end_of_the_stack_stays_in_the_allocation() {
    if !sibling_is_a_tail_call() {
        return;
    }
    for kind in 0..KINDS.len() {
        passes(kind, usize::MAX - 1);
    }
}

#[test]
fn one_slot_less_is_a_fault() {
    if !sibling_is_a_tail_call() {
        return;
    }
    for (kind, (name, _, slots)) in KINDS.into_iter().enumerate() {
        passes(kind, slots);
        let out = child(kind, slots - 1);
        let signal = out.status.signal();
        assert!(
            signal == Some(libc::SIGSEGV) || signal == Some(libc::SIGBUS),
            "{name}, {} slots: {:?} {}",
            slots - 1,
            out.status,
            String::from_utf8_lossy(&out.stdout)
        );
    }
}
