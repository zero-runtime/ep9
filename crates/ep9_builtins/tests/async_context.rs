//! The async context (`Cx::swap_async_context`, ASYNC-CONTEXT of `ep9_vm`'s `jobs.rs`) and the promise hook
//! (`Cx::set_promise_hook`): each reaction, `await` and job runs in the context of the place that made it, and the hook
//! hears of each promise in V8's order.
//!
//! The lines of `golden/async-context.txt` are node v24.22.1's for the same scripts: `run`, `enter` and `ctx` stand for
//! `run`, `enterWith` and `getStore` of an `AsyncLocalStorage`, `hooks` for `v8.promiseHooks.createHook`, with a number for
//! each promise at its first event. Each script runs with the human fast paths on and off and under GC stress.

#[path = "common/promises.rs"]
mod promises;

use std::cell::{Cell, RefCell};

use ep9_vm::{Args, Cx, GlobalId, Isolate, JsObject, JsResult, Local, PromiseEvent};
use promises::{CASES, compile, finish, guarded, isolate, run, take_log, text_of};

const GOLDEN: &str = include_str!("golden/async-context.txt");

/// (fast paths, GC stress). The parent of a promise is known on the fast path of `then` only, as in V8, so the hook has
/// the last 2.
const MODES: [(bool, bool); 3] = [(false, false), (true, false), (true, true)];

thread_local! {
    /// The promises that the hook heard of, in the order of their numbers.
    static SEEN: RefCell<Vec<GlobalId>> = const { RefCell::new(Vec::new()) };
    /// The hook makes a promise itself.
    static INNER: Cell<bool> = const { Cell::new(false) };
    /// The calls of `quiet_hook`.
    static HEARD: Cell<u64> = const { Cell::new(0) };
}

/// A context with the name `v`, or none for undefined.
fn context<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    if v.is_undefined() {
        return Ok(v);
    }
    let o = cx.new_object();
    cx.set(o, "name", v, true)?;
    Ok(o.into())
}

/// `run(name, f)`: `f()` in a new context.
fn run_in<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mine = context(cx, args.get(0))?;
    let before = cx.swap_async_context(mine);
    let r = cx.call(args.get(1), Local::undefined(), &[]);
    cx.swap_async_context(before);
    r
}

/// `enter(name)`: the code from here on is in a new context.
fn enter<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mine = context(cx, args.get(0))?;
    cx.swap_async_context(mine);
    Ok(Local::undefined())
}

/// `ctx()`: the name of the context of now.
fn ctx<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let now = cx.async_context();
    match now.as_object() {
        Some(o) => cx.get(o, "name"),
        None => Ok(now),
    }
}

/// `hooks(on)`: the hook that logs, or none. `'inner'`: it makes a promise in each `init` too.
fn hooks<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    INNER.set(args.get(0).is_string());
    let on = cx.to_boolean(args.get(0));
    cx.set_promise_hook(on.then_some(log_event));
    Ok(Local::undefined())
}

/// The number of the promise `p`, `-` for undefined.
fn number<'s>(cx: &mut Cx<'s>, p: Local<'s>) -> String {
    if p.is_undefined() {
        return "-".into();
    }
    let mut at = None;
    SEEN.with_borrow(|seen| {
        for (i, id) in seen.iter().enumerate() {
            if cx.global_value(*id).is_some_and(|q| q.is_same_bits(&p)) {
                at = Some(i);
            }
        }
    });
    let at = at.unwrap_or_else(|| {
        let id = cx.new_global(p);
        SEEN.with_borrow_mut(|seen| seen.push(id));
        SEEN.with_borrow(Vec::len) - 1
    });
    (at + 1).to_string()
}

fn log_event<'s>(cx: &mut Cx<'s>, event: PromiseEvent, p: Local<'s, JsObject>, parent: Local<'s>) {
    let n = number(cx, p.into());
    let line = match event {
        PromiseEvent::Init => format!("<init {n} {}>", number(cx, parent)),
        PromiseEvent::Before => format!("<before {n}>"),
        PromiseEvent::After => format!("<after {n}>"),
        PromiseEvent::Resolve => format!("<settled {n}>"),
    };
    let g = cx.global();
    let line = cx.new_string(&line).expect("a line");
    let log = cx.get(g, "log").expect("log");
    cx.call(log, Local::undefined(), &[line.into()])
        .expect("logs");
    if event == PromiseEvent::Init && INNER.replace(false) {
        let inner = cx.get(g, "inner").expect("inner");
        cx.call(inner, Local::undefined(), &[]).expect("runs");
        INNER.set(true);
    }
}

fn quiet_hook<'s>(_: &mut Cx<'s>, _: PromiseEvent, _: Local<'s, JsObject>, _: Local<'s>) {
    HEARD.set(HEARD.get() + 1);
}

fn new_isolate(stress: bool) -> Isolate {
    let mut i = isolate(stress, None);
    i.register_host_function("run", 2, run_in);
    i.register_host_function("enter", 1, enter);
    i.register_host_function("ctx", 0, ctx);
    i.register_host_function("hooks", 1, hooks);
    SEEN.with_borrow_mut(Vec::clear);
    i
}

/// Runs `src` behind `head`, then a checkpoint. The lines, and with `rejected` a line for each rejection with no
/// handler and its context.
fn lines(head: &str, src: &str, (on, stress): (bool, bool), rejected: bool) -> Vec<String> {
    let text = text_of(&[head, src].concat());
    guarded(300, move || {
        let mut i = new_isolate(stress);
        i.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            cx.run_script(compile(&text), "context.js").map(|_| ())
        })
        .expect("runs");
        let mut out = take_log();
        i.with_cx(|cx| {
            cx.set_promise_hook(None);
            assert!(cx.async_context().is_undefined(), "a context is left");
            let list = cx.take_rejected_with_contexts()?;
            let n = cx.get(list, "length")?.as_int32().expect("a length");
            for at in (0..n as u64).step_by(3).filter(|_| rejected) {
                let (e, c) = (cx.get_index(list, at + 1)?, cx.get_index(list, at + 2)?);
                let c = cx.get(c.as_object().expect("a context"), "name")?;
                let (e, c) = (cx.to_rust_string(e)?, cx.to_rust_string(c)?);
                out.push(format!("unhandled {e} {c}"));
            }
            Ok(())
        })
        .expect("runs");
        finish(i);
        out
    })
}

/// The cases (name, script, node's lines) of `group` in a text of the form of `golden/promise-set.txt`.
fn cases(text: &'static str, group: &str) -> Vec<[&'static str; 3]> {
    let mut lines = text.lines();
    lines.find(|l| l.strip_prefix("# ") == Some(group));
    let lines: Vec<_> = lines.take_while(|l| !l.starts_with("# ")).collect();
    assert!(!lines.is_empty(), "no group {group}");
    lines
        .chunks(3)
        .map(|c| [&c[0][2..], c[1], &c[2][2..]])
        .collect()
}

fn check(group: &str, head: &str, modes: &[(bool, bool)]) {
    let mut wrong = Vec::new();
    for [name, src, want] in cases(GOLDEN, group) {
        let (src, tracked) = match src.strip_prefix("@T ") {
            Some(src) => (src, true),
            None => (src, false),
        };
        for &mode in modes {
            let got = lines(head, src, mode, tracked).join("|");
            if got != want {
                wrong.push(format!("{name} {mode:?}\n  got  {got}\n  want {want}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn each_callback_runs_in_the_context_that_made_it() {
    check("context", "", &MODES);
}

#[test]
fn the_hook_hears_of_each_promise_in_node_order() {
    let inner = "function inner() { Promise.resolve(5).then(() => log('inner')); } hooks(true); ";
    check("hooks", inner, &MODES[1..]);
}

/// The scripts of the promise set give the lines of node in a context too, and with a promise hook: other forms of the
/// reactions and the jobs, and the same order.
#[test]
fn the_promise_set_gives_the_same_lines_in_a_context_and_with_a_hook() {
    let groups = CASES.lines().filter_map(|l| l.strip_prefix("# "));
    let mut wrong = Vec::new();
    let mut n = 0;
    for group in groups {
        for [name, src, want] in cases(CASES, group) {
            n += 1;
            for (way, on) in [
                ("enter", true),
                ("enter", false),
                ("hook", true),
                ("both", true),
            ] {
                let text = text_of(src);
                let got = guarded(120, move || {
                    let mut i = new_isolate(false);
                    HEARD.set(0);
                    let r = i.with_cx_checkpoint(|cx| {
                        cx.set_human_fast_paths(on);
                        if way != "enter" {
                            cx.set_promise_hook(Some(quiet_hook));
                        }
                        if way != "hook" {
                            let c = cx.new_object();
                            cx.swap_async_context(c);
                        }
                        cx.run_script(compile(&text), "promises.js").map(|_| ())
                    });
                    assert!(way == "enter" || HEARD.get() > 0, "the hook heard nothing");
                    let out = take_log();
                    let _ = i.with_cx(|cx| {
                        cx.set_promise_hook(None);
                        Ok(())
                    });
                    finish(i);
                    r.map(|_| out.join("|")).map_err(|e| e.message)
                });
                if got.as_deref() != Ok(want) {
                    wrong.push(format!(
                        "{group}: {name}: {way} {on}\n  got  {got:?}\n  want {want}"
                    ));
                }
            }
        }
    }
    assert!(n > 60, "{n} cases");
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Promises and functions of a second realm, whose reactions are always cells.
#[test]
fn a_context_goes_through_2_realms() {
    let src = "var o = createRealm(), d = defer(); o.log = log; o.ctx = ctx; o.d = d;
        var f = o.Function('v', 'log(v, ctx());');
        run(1, () => { o.Promise.resolve('a').then(f).then(() => log('b', ctx())); d.p.then(f); });
        run(2, () => o.Function('return (async () => { await 1; log(\"c\", ctx()); await d.p; log(\"d\", ctx()); })()')());
        run(3, () => d.res('e'));";
    for mode in MODES {
        let want = ["a 1", "c 2", "e 1", "b 1", "d 2"];
        assert_eq!(lines("", src, mode, false), want, "{mode:?}");
    }
}

/// A termination and a throw in a context leave none for the code after them.
#[test]
fn a_stopped_run_leaves_no_context() {
    for stress in [false, true] {
        guarded(300, move || {
            let mut i = new_isolate(stress);
            for src in [
                "run(1, () => { stop(); while (true); });",
                "run(1, () => Promise.resolve().then(() => { stop(); while (true); }).then(() => log('never')));",
                "run(1, () => (async () => { await 1; stop(); while (true); })());",
                "hooks(true); run(1, () => Promise.resolve().then(() => { stop(); while (true); }));",
                "hooks(false); throw 1;",
            ] {
                let text = text_of(src);
                let r =
                    i.with_cx_checkpoint(|cx| cx.run_script(compile(&text), "stop.js").map(|_| ()));
                assert!(r.is_err(), "{src}");
                take_log();
                let text = text_of("log(ctx()); Promise.resolve(1).then((v) => log(v, ctx()));");
                i.with_cx_checkpoint(|cx| {
                    cx.set_promise_hook(None);
                    // (a throw at the top leaves the context of its place for the report)
                    cx.swap_async_context(Local::undefined());
                    cx.run_script(compile(&text), "after.js").map(|_| ())
                })
                .expect("runs");
                assert_eq!(take_log(), ["undefined", "1 undefined"], "{src}");
            }
            finish(i);
        });
    }
}

/// A hook that ends the run: nothing of the program comes after the poll behind it, and the isolate goes on.
#[test]
fn a_hook_can_terminate() {
    fn stops<'s>(cx: &mut Cx<'s>, event: PromiseEvent, _: Local<'s, JsObject>, _: Local<'s>) {
        if event as i32 != HEARD.get() as i32 {
            return;
        }
        let g = cx.global();
        let stop = cx.get(g, "stop").expect("stop");
        cx.call(stop, Local::undefined(), &[]).expect("stops");
        // (the poll of a loop or a call throws here)
        while cx.poll_interrupt_now().is_ok() {}
    }
    for event in [
        PromiseEvent::Init,
        PromiseEvent::Before,
        PromiseEvent::After,
        PromiseEvent::Resolve,
    ] {
        guarded(120, move || {
            let mut i = new_isolate(false);
            HEARD.set(event as u64);
            let text = text_of(
                "(async () => { await 1; await 2; await 3; log('never'); })(); (() => {})();
                Promise.resolve().then(() => 0).then(() => 0).then(() => 0).then(() => 0).then(() => log('never'));",
            );
            let r = i.with_cx_checkpoint(|cx| {
                cx.set_promise_hook(Some(stops));
                cx.run_script(compile(&text), "stops.js").map(|_| ())
            });
            assert!(r.is_err_and(|e| e.terminated), "{event:?}");
            assert_eq!(take_log(), [""; 0], "{event:?}");
            let text = text_of("Promise.resolve(1).then((v) => log(v));");
            i.with_cx_checkpoint(|cx| {
                cx.set_promise_hook(None);
                cx.run_script(compile(&text), "after.js").map(|_| ())
            })
            .expect("runs");
            assert_eq!(take_log(), ["1"], "{event:?}");
            finish(i);
        });
    }
}

/// A context lives as long as something that waits holds it, and no longer.
#[test]
fn a_context_is_freed_with_what_holds_it() {
    let make = "var refs = [], keep = [];
        const held = (how) => { run(how, () => { refs.push([how, new WeakRef(at())]); ways[how](); }); };
        const ways = {
          then() { const d = defer(); d.p.then(() => log('then', ctx())); keep.push(d.res); },
          behind() { const d = defer(); d.p.then(() => 0); d.p.then(() => log('behind', ctx())); keep.push(d.res); },
          await() { const d = defer(); (async () => { await d.p; log('await', ctx()); })(); keep.push(d.res); },
          adopted() { const d = defer(); Promise.resolve().then(() => d.p).then(() => log('adopted', ctx())); keep.push(d.res); },
          generator() { const d = defer(); (async () => { for await (const v of (async function* () { yield d.p; })()) log('generator', ctx()); })(); keep.push(d.res); },
          gone() { defer().p.then(() => 0); (async () => { await defer().p; })(); },
          done() { Promise.resolve(1).then(() => 0); (async () => { await 1; })(); },
        };
        for (const how in ways) held(how);";
    let look = "log(refs.filter(([, r]) => r.deref()).map(([how]) => how));";
    // (deref keeps a target to the end of the job, so the next collection is in another run)
    fn at<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        _args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        Ok(cx.async_context())
    }
    for stress in [false, true] {
        guarded(300, move || {
            let mut i = new_isolate(stress);
            i.register_host_function("at", 0, at);
            let mut go = |src: &str| {
                let text = text_of(src);
                i.with_cx_checkpoint(|cx| cx.run_script(compile(&text), "held.js").map(|_| ()))
                    .expect("runs");
                for _ in 0..3 {
                    i.collect_garbage();
                }
                take_log()
            };
            assert_eq!(go(make), [""; 0]);
            assert_eq!(go(look), ["then,behind,await,adopted,generator"]);
            let mut ran = go("keep.splice(0).forEach((f) => f(1));");
            ran.sort();
            let want = ["adopted", "await", "behind", "generator", "then"];
            assert_eq!(ran, want.map(|how| format!("{how} {how}")));
            assert_eq!(go(look), [""]);
            finish(i);
        });
    }
}

/// [`run`] is for the scripts with no context: they never see one.
#[test]
fn there_is_no_context_at_the_start() {
    assert_eq!(run("log(1);", true, false).0, Ok(vec!["1".into()]));
    assert_eq!(lines("", "log(ctx());", MODES[0], false), ["undefined"]);
}
