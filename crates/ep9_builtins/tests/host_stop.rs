//! A prompt termination that comes while a host function runs (`TerminateHandle::terminate_promptly`): the
//! loop that calls the function ends at its next back edge or call. A host call takes no unit of the interrupt budget (H23), so without a look at the end
//! of the call such a loop goes on until 10,000 back edges are done, and one call can take seconds.

mod common;

use std::cell::{Cell, RefCell};

use common::on_big_stack;
use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_vm::{Args, Cx, JsResult, Local, TerminateHandle};

thread_local! {
    static CALLS: Cell<u32> = const { Cell::new(0) };
    static STOP: RefCell<Option<TerminateHandle>> = const { RefCell::new(None) };
}

/// The call of `slow` that asks for the termination, as another thread does it.
const AT: u32 = 5;

fn slow<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = CALLS.get() + 1;
    CALLS.set(n);
    if n == AT {
        STOP.with(|s| s.borrow().as_ref().expect("a handle").terminate_promptly());
    }
    Ok(Local::undefined())
}

/// Runs `src` until the termination ends it; the number of calls of `slow`.
fn calls(src: &'static str, fast: bool) -> u32 {
    on_big_stack(move || {
        let opts = SourceOpts::script(Strictness::Sloppy);
        let unit = ep9_frontend::compile(src, opts, CompileOptions::default())
            .expect("the script compiles");
        let mut iso = common::isolate(false);
        iso.register_host_function("slow", 0, slow);
        STOP.with(|s| *s.borrow_mut() = Some(iso.terminate_handle()));
        let r = iso.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(fast);
            cx.run_script(unit, "stop.js").map(|_| ())
        });
        assert!(r.is_err_and(|e| e.terminated), "{src}");
        CALLS.get()
    })
}

#[test]
fn a_loop_of_host_calls_ends_after_the_call_that_saw_the_termination() {
    for src in [
        "for (;;) slow();",
        "for (;;) slow(1, 2, 3, 4, 5);",
        "for (;;) slow(...[1, 2]);",
        "const o = { slow }; for (;;) o.slow();",
        "const o = { slow }; for (;;) o['slow'](1);",
        "const o = Object.defineProperty({}, 'x', { get: slow, set: slow }); for (;;) o.x;",
        "const o = Object.defineProperty({}, 'x', { get: slow, set: slow }); for (;;) o.x = 1;",
        "for (;;) slow.call(1, 2);",
        "for (;;) slow.apply(null, [1]);",
        "const f = slow.bind(null, 1); for (;;) f();",
        "for (;;) Reflect.apply(slow, null, []);",
        "for (;;) [1].forEach(slow);",
        "for (;;) `${{ toString: slow }}`;",
        "const p = new Proxy({}, { get: slow }); for (;;) p.x;",
        "for (;;) try { slow(); } catch {} finally { continue; }",
        "function f() { slow(); return f; } for (;;) f();",
        "const f = () => { slow(); Promise.resolve().then(f); }; f();",
        "(async () => { for (;;) { await null; slow(); } })();",
    ] {
        for fast in [true, false] {
            let n = calls(src, fast);
            assert!((AT..=AT + 1).contains(&n), "{n} calls, fast {fast}: {src}");
        }
    }
}
