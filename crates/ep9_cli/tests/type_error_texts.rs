//! The text of a TypeError that needs a parse (`o['k'] is not a function` at a place that the bytes
//! around it do not answer) in the states where a throw could find no room, no time or no worker:
//!
//! ```text
//! the stack is full            the text, or the RangeError of the full stack; the process goes on
//! a termination comes          the run ends, and the isolate works again
//! in a host function, and in   the text; isolates of one thread share the front end worker of the
//! an isolate inside another    thread, and it is free while JS runs
//! the isolate is gone          the next one of the thread has the texts of its own program
//! ```
//!
//! The states of the worker itself are in `ep9_frontend`, `src/site_text/tests.rs`.

use std::cell::RefCell;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_vm::{Args, Cx, Isolate, IsolateConfig, JsResult, Local};

/// `ep9 --stack-size <mib> -e <script>`: a process of its own, so an abort fails one case.
fn ep9(mib: &str, script: &str) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(["--stack-size", mib, "-e", script])
        .output()
        .expect("run ep9");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

/// A recursion fills the native stack (through a host function) or the VM stack (JS calls only). On
/// the way back each level throws at a place that no throw had before, the first one with no room for
/// one more call.
#[test]
fn a_throw_on_a_full_stack() {
    let recursions = [
        ("native stack", "[0].forEach(deep)"),
        ("VM stack", "deep()"),
    ];
    for (name, again) in recursions {
        let script = format!(
            "var o = {{}}, texts = [], F = [];
             for (var i = 0; i < 40; i++) F.push(new Function('o', 'return o[\"k' + i + '\"](1);'));
             function deep() {{
               try {{ {again}; }} catch (e) {{
                 if (!(e instanceof RangeError)) throw e;
                 if (texts.length < F.length) {{
                   var f = F[texts.length];
                   try {{ f(o); }} catch (x) {{ texts.push(String(x)); }}
                 }}
                 throw e;
               }}
             }}
             try {{ deep(); }} catch (e) {{ print(String(e)); }}
             var full = 'RangeError: Maximum call stack size exceeded', bad = [], right = 0;
             texts.forEach(function (t, i) {{
               if (t === 'TypeError: o.k' + i + ' is not a function') right++;
               else if (t !== full) bad.push(t);
             }});
             print('right', right > 0, 'other', bad.join('|'));
             try {{ o['after'](); }} catch (e) {{ print(String(e)); }}"
        );
        for mib in ["1", "2", "4", "64"] {
            let (code, stdout, stderr) = ep9(mib, &script);
            assert_eq!(
                (code, stdout.as_str()),
                (
                    Some(0),
                    "RangeError: Maximum call stack size exceeded\nright true other \n\
                     TypeError: o.after is not a function\n"
                ),
                "{name}, {mib} MiB: {stderr}"
            );
        }
    }
}

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// `print(text)`.
fn print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = cx.to_rust_string(args.get(0))?;
    OUT.with_borrow_mut(|out| out.push(text));
    Ok(Local::undefined())
}

/// `callHost(f, o)`: `f(o)` from a host function.
fn call_host<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.call(args.get(0), Local::undefined(), &[args.get(1)])
}

/// `inOtherIsolate()`: a program with a TypeError in a new isolate on this thread, which is gone when
/// the call ends.
fn in_other_isolate<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut other = isolate();
    run(&mut other, &throws("inner")).expect("runs");
    Ok(Local::undefined())
}

fn isolate() -> Isolate {
    let mut isolate = Isolate::new(IsolateConfig {
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    })
    .expect("an isolate");
    isolate.set_site_text_hook(Some(ep9_frontend::site_text));
    isolate.register_host_function("print", 1, print);
    isolate.register_host_function("callHost", 2, call_host);
    isolate.register_host_function("inOtherIsolate", 0, in_other_isolate);
    isolate
}

/// The error of the run: its message, and whether a termination ended it.
fn run(isolate: &mut Isolate, script: &str) -> Result<(), (String, bool)> {
    let options = CompileOptions {
        embed_source: true,
        ..CompileOptions::default()
    };
    let unit = ep9_frontend::compile(script, SourceOpts::script(Strictness::Sloppy), options);
    let unit = unit.expect("the script compiles");
    isolate
        .with_cx_checkpoint(|cx| cx.run_script(unit, "test.js").map(|_| ()))
        .map_err(|e| (e.message, e.terminated))
}

/// A program that prints the message of a call of `o[name]`. The place is the same for names of one
/// length.
fn throws(name: &str) -> String {
    format!(
        "var f = function (o) {{ o['{name}'](1); }}; try {{ f({{}}); }} catch (e) {{ print(e.message); }}"
    )
}

/// Runs `job` on a thread with the stack of an isolate thread, and gives its result. A job that hangs
/// fails after a minute.
fn on_thread<R: Send + 'static>(job: impl FnOnce() -> R + Send + 'static) -> R {
    let (done, wait) = mpsc::channel();
    let thread = std::thread::Builder::new().stack_size(64 << 20);
    let started = thread.spawn(move || done.send(job()));
    let result = wait.recv_timeout(Duration::from_secs(60));
    drop(started.expect("a thread"));
    result.expect("an answer in a minute")
}

#[test]
fn a_throw_in_a_host_function_and_in_an_isolate_inside_another() {
    let lines = on_thread(|| {
        let mut outer = isolate();
        let script = [
            "function g(o) { o['first'](1); }",
            "try { callHost(g, {}); } catch (e) { print(e.message); }",
            "try { callHost(function (o) { inOtherIsolate(); o['outer'](1); }, {}); } catch (e) { print(e.message); }",
            "try { callHost({}['none'], 1); } catch (e) { print(e.constructor.name); }",
        ];
        run(&mut outer, &script.join("\n")).expect("runs");
        OUT.take()
    });
    assert_eq!(
        lines,
        [
            "o.first is not a function",
            "o.inner is not a function",
            "o.outer is not a function",
            "TypeError"
        ]
    );
}

#[test]
fn an_isolate_after_one_that_is_gone() {
    let lines = on_thread(|| {
        for name in ["one", "two", "six"] {
            let mut isolate = isolate();
            run(&mut isolate, &throws(name)).expect("runs");
        }
        OUT.take()
    });
    assert_eq!(
        lines,
        ["one", "two", "six"].map(|n| format!("o.{n} is not a function"))
    );
}

/// Nearly all the time of the loop goes into the parses: 5,000 places are more than the isolate keeps
/// answers for. The termination comes from another thread, so it lands in a parse again and again.
#[test]
fn a_termination_while_the_texts_are_made() {
    on_thread(|| {
        let mut isolate = isolate();
        let mut script = String::from("var F = [];\n");
        for i in 0..5_000 {
            script += &format!("F.push(function (o) {{ o['k{i}'](1); }});\n");
        }
        script += "var n = 0, all = function () { for (;;) for (var f of F) try { f({}); } catch (e) { n += e.message.length; } };";
        run(&mut isolate, &script).expect("runs");
        for i in 0..6 {
            let handle = isolate.terminate_handle();
            let stop = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_micros(500 + 1370 * i));
                handle.terminate();
            });
            let (_, terminated) = run(&mut isolate, "all();").expect_err("a termination");
            assert!(terminated);
            stop.join().expect("no panic");
        }
        run(&mut isolate, "if (!(n > 0)) throw new Error('no text');").expect("runs");
        run(&mut isolate, &throws("again")).expect("runs");
        assert_eq!(OUT.take(), ["o.again is not a function"]);
    });
}
