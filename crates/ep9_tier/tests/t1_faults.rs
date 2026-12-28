//! What can go wrong while form T text is on the native stack: the text is called by nobody and
//! calls Rust, so each of these must find its way through the 1 native record that it holds.
//!
//! | Test | From inside the text | It shows |
//! |---|---|---|
//! | `a_panic_walks_through_the_text` | a panic in a host function, 5 direct calls deep, in a child process | the walk of the panic hook finds 1 frame of T1 text and then the Rust frames of the thread; the process ends, no T1 frame is unwound |
//! | `the_guard_page_ends_the_process` | the native stack of a host function runs into the guard page, in a child process | the handler of `std` says so and the process dies from it |
//! | `a_bad_address_ends_the_process` | a host function reads address 8, in a child process | the process dies from the fault |
//! | `a_throw_crosses_1000_frames` | a throw through 1,000 T1 frames, with and without a `finally` in each | the T0 result, the T0 stack text, and the native stack is where it was |
//! | `the_native_limit_is_a_range_error` | T1 code and host functions that call each other until the native stack ends | a RangeError that JS catches, again and again |
//! | `another_thread_interrupts_and_stops_the_text` | a callback of another thread at a poll, which then asks for the end | the callback walks through 1 frame of T1 text; the run ends as terminated |
//! | `a_collection_below_1000_frames` | a GC with a scan of the native stack, full and minor, under 1,000 T1 frames | each object of each frame is there, and the heap check after the GC finds nothing |
//!
//! Every test body runs on a worker thread with a time guard of 120 s.
#![cfg(all(
    feature = "jit",
    any(unix, windows),
    any(target_arch = "aarch64", target_arch = "x86_64")
))]

#[allow(dead_code)]
#[path = "common/t1.rs"]
mod t1;

use std::cell::{Cell, RefCell};
use std::process::{Command, Output};
use std::sync::mpsc;
use std::time::Duration;

use ep9_baseline::Control;
use ep9_platform::unwind::native_return_addresses;
use ep9_vm::tier::TierStart;
use ep9_vm::{Args, Cx, Dispatch, ExecOptions, Isolate, IsolateConfig, JsResult, Local};
use t1::{HOOKS, Plan, isolate_with, plan, seen, t0_isolate};

/// The most frames that a walk takes (in a build with no optimization the T0 handlers nest).
const MAX_FRAMES: usize = 100_000;

fn guarded<T: Send + 'static>(mib: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    let h = std::thread::Builder::new()
        .stack_size(mib << 20)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .unwrap();
    match rx.recv_timeout(Duration::from_secs(120)) {
        Ok(v) => v,
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("time guard: no result after 120 s"),
        Err(mpsc::RecvTimeoutError::Disconnected) => match h.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!("the worker sends before it ends"),
        },
    }
}

fn arm() -> Plan {
    Plan {
        control: Control::Threaded,
        count: false,
        ..Plan::default()
    }
}

/// Past the record window, where calls can be direct ones (`t1_direct.rs`).
const PAST_THE_WINDOW: &str = "for (let i = 0; i < 100; i++);";

thread_local! {
    /// What `fault` does.
    static FAULT: Cell<Fault> = const { Cell::new(Fault::Panic) };
    /// The native walk of the thread before the script ran.
    static BELOW: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    /// The native stack address that each `sp` saw.
    static STACK: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    Panic,
    GuardPage,
    BadAddress,
}

/// Uses up the native stack.
#[inline(never)]
fn deeper(n: u64) -> u64 {
    let page = std::hint::black_box([n; 128]);
    // Never: the stack ends long before.
    if page[7] == u64::MAX {
        return 0;
    }
    deeper(page[7] + 1) + page[n as usize % 128]
}

/// `fault()`: what [`FAULT`] says.
fn fault<'s>(_: &mut Cx<'s>, this: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    match FAULT.get() {
        Fault::Panic => panic!("the planned panic"),
        Fault::GuardPage => eprintln!("{}", deeper(1)),
        // SAFETY: no page is at address 8: the read ends this child process.
        Fault::BadAddress => eprintln!("{}", unsafe {
            std::ptr::read_volatile(std::hint::black_box(8) as *const u64)
        }),
    }
    Ok(this)
}

/// `sp(x)`: notes the address of a local of this function; x.
#[inline(never)]
fn sp<'s>(_: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let here = 0u64;
    let at = std::hint::black_box(&raw const here).addr();
    STACK.with(|s| s.borrow_mut().push(at));
    Ok(args.get(0))
}

/// `hcall(f, x)`: `f(x)`, called from Rust.
fn hcall<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let (f, x) = (args.get(0), args.get(1));
    cx.call(f, this, &[x])
}

/// `collect(minor)`: a GC here, with a scan of the native stack.
fn collect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    if cx.to_boolean(args.get(0)) {
        cx.collect_garbage_minor();
    } else {
        cx.collect_garbage();
    }
    Ok(this)
}

/// The completion text of `src` in `iso`, or the exception.
fn text(iso: &mut Isolate, src: &str) -> Result<String, ep9_vm::Exception> {
    iso.register_host_function("fault", 0, fault);
    iso.register_host_function("sp", 1, sp);
    iso.register_host_function("hcall", 2, hcall);
    iso.register_host_function("collect", 1, collect);
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    iso.with_cx(|cx| {
        let v = cx.run_script(unit, "t.js")?;
        Ok(cx.display(v))
    })
}

fn t0(src: &str) -> String {
    plan(None);
    text(&mut t0_isolate(), src).expect("T0 completes")
}

/// The result of `src` with form T code for each function, in `iso`.
fn t1(iso: &mut Isolate, src: &str) -> Result<String, ep9_vm::Exception> {
    plan(Some(arm()));
    let r = text(iso, src);
    let offers = seen();
    plan(None);
    let mut functions = offers.iter().filter(|s| s.function_id != 0).peekable();
    assert!(functions.peek().is_some(), "{src}: no offer");
    assert!(functions.all(|s| s.result.is_ok()), "{src}: {offers:?}");
    r
}

/// The number of frames of T1 text in the walk `ips`; it must end with the Rust frames of the
/// thread ([`BELOW`]).
fn walk_ends(ips: &[usize]) -> usize {
    let below = BELOW.with(|b| b.borrow().clone());
    assert!(
        below.len() >= 2 && ips.ends_with(&below[below.len() - 2..]),
        "{ips:x?} ends with {below:x?}"
    );
    let ranges: Vec<_> = seen().into_iter().filter_map(|s| s.result.ok()).collect();
    ips.iter()
        .filter(|&ip| ranges.iter().any(|r| r.contains(ip)))
        .count()
}

const CHILD: &str = "EP9_T1_FAULT";

/// The body of the child processes: a fault 5 direct calls deep in T1 code. It ends the process.
#[test]
fn the_child_of_a_fault() {
    let what = match std::env::var(CHILD).as_deref() {
        Ok("panic") => Fault::Panic,
        Ok("guard page") => Fault::GuardPage,
        Ok("bad address") => Fault::BadAddress,
        _ => return,
    };
    if what == Fault::Panic {
        std::panic::set_hook(Box::new(|info| {
            // The first panic: the second one is the refusal to unwind the table function.
            let first = info.to_string().contains("the planned panic");
            eprintln!("child: {info}");
            if first {
                let frames = walk_ends(&native_return_addresses(MAX_FRAMES));
                eprintln!("child: {frames} frames of T1 text");
                // `std` walks in its own way: it must find a function of this file below the text.
                let trace = std::backtrace::Backtrace::force_capture().to_string();
                let found = trace.contains("t1_faults::text");
                eprintln!("child: std found the caller: {found}");
            }
        }));
    }
    guarded(16, move || {
        FAULT.set(what);
        BELOW.with(|b| *b.borrow_mut() = native_return_addresses(MAX_FRAMES));
        let src = format!(
            "{PAST_THE_WINDOW}
             function f5(x) {{ if (x > 6) fault(); return x + 1; }}
             function f4(x) {{ return f5(x) + 1; }}
             function f3(x) {{ return f4(x) + 1; }}
             function f2(x) {{ return f3(x) + 1; }}
             function f1(x) {{ return f2(x) + 1; }}
             function run(n) {{ let s = 0; for (let k = 0; k < n; k++) s = f1(k); return s; }}
             run(20);"
        );
        eprintln!("child: start");
        let r = t1(&mut isolate_with(Dispatch::Sibling), &src);
        eprintln!("child: the script gave {r:?}");
    });
}

fn child(what: &str) -> (Output, String) {
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "the_child_of_a_fault",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, what)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    println!("{what}: {:?}\n{err}", out.status);
    assert!(err.contains("child: start"), "{err}");
    assert!(!err.contains("child: the script gave"), "{err}");
    (out, err)
}

/// The child died from the signal (unix) or with the status (Windows).
fn died(out: &Output, signals: &[i32], status: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        let _ = status;
        let got = out.status.signal();
        assert!(got.is_some_and(|s| signals.contains(&s)), "{got:?}");
    }
    #[cfg(windows)]
    {
        let _ = signals;
        let got = out.status.code().map(|c| c as u32);
        assert_eq!(got, Some(status), "{got:x?}");
    }
}

#[test]
fn a_panic_walks_through_the_text() {
    let (out, err) = child("panic");
    assert!(err.contains("the planned panic"), "{err}");
    assert!(err.contains("child: 1 frames of T1 text"), "{err}");
    assert!(err.contains("child: std found the caller: true"), "{err}");
    // SIGABRT; the fail-fast status of Windows.
    died(&out, &[6], 0xc000_0409);
}

#[test]
fn the_guard_page_ends_the_process() {
    let (out, err) = child("guard page");
    assert!(err.contains("has overflowed its stack"), "{err}");
    // SIGABRT by the handler of `std`; STATUS_STACK_OVERFLOW.
    died(&out, &[6], 0xc000_00fd);
}

#[test]
fn a_bad_address_ends_the_process() {
    let (out, _) = child("bad address");
    // SIGSEGV, or SIGBUS (10 on macOS, 7 on Linux); STATUS_ACCESS_VIOLATION.
    died(&out, &[11, 10, 7], 0xc000_0005);
}

#[test]
fn a_throw_crosses_1000_frames() {
    guarded(512, || {
        let src = format!(
            "{PAST_THE_WINDOW} let cleaned = 0;
             function down(n, x) {{ if (n === 0) throw new TypeError('t' + x); return down(n - 1, x) + 1; }}
             function clean(n, x) {{
               if (n === 0) throw x;
               try {{ return clean(n - 1, x) + 1; }} finally {{ cleaned++; }}
             }}
             function one(x) {{ try {{ return down(1000, x); }} catch (e) {{ return e.message + e.stack; }} }}
             function two(x) {{ try {{ return clean(1000, x); }} catch (e) {{ return e; }} }}
             const r = [];
             for (let k = 0; k < 20; k++) {{ sp(0); r.push(one(k), two(k)); }}
             r.join() + cleaned;"
        );
        let want = t0(&src);
        assert!(want.starts_with("t0TypeError: t0\n    at down") && want.ends_with(",1920000"));
        STACK.with(|s| s.borrow_mut().clear());
        let got = t1(&mut isolate_with(Dispatch::Sibling), &src).expect("T1 completes");
        assert_eq!(got, want);
        let stack = STACK.with(|s| s.take());
        assert_eq!(stack.len(), 20);
        // In a build with no optimization the T0 handlers of the script nest.
        if t1::sibling_is_a_tail_call() {
            assert!(stack.iter().all(|a| *a == stack[0]), "{stack:x?}");
        }
    });
}

#[test]
fn the_native_limit_is_a_range_error() {
    guarded(16, || {
        let src = format!(
            "{PAST_THE_WINDOW} let deep = 0;
             function again(n) {{ deep = n; return hcall(again, n + 1) + 1; }}
             function run() {{
               deep = 0;
               try {{ return again(0); }} catch (e) {{ return e.name + (deep > 10); }}
             }}
             function fine(x) {{ return hcall(x => x + 1, x); }}
             const r = []; for (let k = 0; k < 5; k++) r.push(run(), fine(k)); r.join();"
        );
        let want =
            "RangeErrortrue,1,RangeErrortrue,2,RangeErrortrue,3,RangeErrortrue,4,RangeErrortrue,5";
        assert_eq!(t0(&src), want);
        let got = t1(&mut isolate_with(Dispatch::Sibling), &src);
        assert_eq!(got.expect("T1 completes"), want);
    });
}

#[test]
fn another_thread_interrupts_and_stops_the_text() {
    for src in [
        "function g() { for (;;); } g();",
        "function f(x) { return x; } function g() { for (;;) f(1); } g();",
        "function h(n) { if (n > 0) { h(n - 1); h(n - 1); } } h(60);",
        "function g(o) { for (;;) o.a = o.a + 1.5; } g({ a: 0 });",
    ] {
        guarded(512, move || {
            BELOW.with(|b| *b.borrow_mut() = native_return_addresses(MAX_FRAMES));
            let mut iso = isolate_with(Dispatch::Sibling);
            let (interrupt, end) = (iso.interrupt_handle(), iso.terminate_handle());
            let (tx, rx) = mpsc::channel();
            let other = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                for i in 0..20 {
                    let (tx, end) = (tx.clone(), end.clone());
                    interrupt.request(Box::new(move || {
                        let _ = tx.send(walk_ends(&native_return_addresses(MAX_FRAMES)));
                        if i == 19 {
                            end.terminate();
                        }
                    }));
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
            let r = t1(&mut iso, src);
            other.join().expect("the other thread");
            assert!(r.expect_err("terminated").terminated, "{src}");
            // The code of the function is what runs: each poll has its text, once.
            let frames: Vec<usize> = rx.try_iter().collect();
            assert_eq!(frames, vec![1; 20], "{src}");
        });
    }
}

#[test]
fn a_collection_below_1000_frames() {
    guarded(512, || {
        let src = format!(
            "{PAST_THE_WINDOW}
             function down(n, up) {{
               const mine = {{ n, up, half: n + 0.5, text: 's' + n }};
               const below = n === 0 ? (collect(false), collect(true), 0) : down(n - 1, mine);
               return below + mine.half + mine.text.length + (up === null ? 0 : up.n);
             }}
             const r = []; for (let k = 0; k < 6; k++) r.push(down(1000, null)); r.join();"
        );
        let want = t0(&src);
        for verify in [false, true] {
            let mut config = IsolateConfig {
                dispatch: Dispatch::Sibling,
                ..IsolateConfig::default()
            };
            config.heap.verify_after_gc = verify;
            let exec = ExecOptions::jit().tier_hooks(&HOOKS, TierStart::FirstEntry);
            let mut iso = Isolate::new_with(config, exec).expect("an isolate");
            let before = iso.gc_stats().collections;
            assert_eq!(t1(&mut iso, &src).expect("T1 completes"), want);
            assert!(iso.gc_stats().collections >= before + 12);
        }
    });
}
