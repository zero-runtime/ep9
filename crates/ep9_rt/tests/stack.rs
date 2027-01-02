//! What an error keeps (the frames of `ep9_vm`'s `stack_frames.rs`): things that no program can compare with
//! node, as V8 keeps the function and the receiver of each frame until the first read of `stack`.

use std::process::Command;

fn ep9rt(args: &[&str], code: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
        .args(args)
        .args(["-e", code])
        .output()
        .expect("run ep9rt");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Errors that live and are never read: the receivers and the closures of their frames die. Then the text
/// still has their names.
const KEPT: &str = "
const refs = [], errors = [];
function make(i) {
  class Holder {
    constructor() { this.big = new Array(1000).fill(i); }
    strict() { return new Error('e' + i); }
  }
  const o = new Holder();
  const plain = { sloppy() { return o.strict(); } };
  const closure = () => plain.sloppy();
  refs.push(new WeakRef(o), new WeakRef(plain), new WeakRef(closure), new WeakRef(Holder));
  errors.push(closure());
}
for (let i = 0; i < 100; i++) make(i);
setTimeout(() => {
  gc();
  setTimeout(() => {
    gc();
    // Each kind on its own: an error that kept one kind only would keep all 100 of it. (Some can live without
    // an error, more in a build with no optimization.)
    const live = [0, 0, 0, 0];
    refs.forEach((r, i) => { if (r.deref() !== undefined) live[i % 4]++; });
    print(live.every((n) => n < 50) || live.join());
    print(errors[7].stack.split('\\n').slice(0, 5).map((l) => l.replace(/ \\(.*/, '').trim()).join(' | '));
  }, 1);
}, 1);
";

#[test]
fn an_error_keeps_no_receiver_and_no_function() {
    let want = "true\nError: e7 | at Holder.strict | at Object.sloppy | at closure | at make\n";
    assert_eq!(ep9rt(&[], KEPT), want);
    // With no optimization the loop of T0 has one frame of 264 KiB, and an old word in the part that no instruction
    // writes can hold a cell with all of them. An error that kept them would do so at each rhythm of the collections.
    let got = ["--gc-stress=50", "--gc-stress=61", "--gc-stress=73"].map(|n| ep9rt(&[n], KEPT));
    assert!(got.iter().any(|out| out == want), "{got:?}");
}

/// `CallSite.getThis` and `getFunction` of sloppy code need them: they are kept only while the program has
/// its own `prepareStackTrace`, and only until the first read.
const HELD: &str = "
const refs = [], errors = [];
Error.prepareStackTrace = (e, sites) => sites.map((s) => typeof s.getThis() + ' ' + typeof s.getFunction());
function make() {
  const o = { m: Function('return new Error()') };
  refs.push(new WeakRef(o));
  errors.push(o.m());
}
for (let i = 0; i < 100; i++) make();
const live = () => refs.filter((r) => r.deref() !== undefined).length;
setTimeout(() => {
  gc();
  print(live() === 100, new Set(errors.map((e) => e.stack[0])).size, errors[3].stack[0]);
  setTimeout(() => {
    setTimeout(() => {
      gc();
      print(live() < 50 || live(), errors[3].stack[0]);
    }, 1);
  }, 1);
}, 1);
";

#[test]
fn the_receiver_is_kept_for_a_prepare_stack_trace_of_the_program() {
    assert_eq!(
        ep9rt(&[], HELD),
        "true 1 object function\ntrue object function\n"
    );
}

/// The words of many frames go from the native stack to a heap cell in the middle of the walk.
const LONG: &str = "
Error.stackTraceLimit = 300;
class A { m(n) { return n === 0 ? new Error('x') : this.b.m(n - 1); } }
class B extends A {}
const a = new A(), b = new B();
a.b = b;
b.b = a;
b.m = function other(n) { return n === 0 ? new Error('x') : this.b.m(n - 1); };
let bad = 0;
for (let i = 0; i < 10; i++) {
  const n = 50 + i, lines = a.m(n).stack.split('\\n').slice(1, n + 2);
  lines.reverse().forEach((l, j) => {
    if (!l.includes(j % 2 ? 'at B.other [as m]' : 'at A.m')) bad++;
  });
}
print(bad);
";

#[test]
fn long_walks_survive_collections() {
    for args in [["--gc-stress=1"], ["--gc-stress=7"]] {
        assert_eq!(ep9rt(&args, LONG), "0\n", "{args:?}");
    }
}

/// The names cost an error a bounded time when it is made: V8 looks at the whole text in front of a function
/// with no name, and at each prototype of the receiver.
const FAR: &str = "
const first = (e) => e.stack.split('\\n')[1].replace(/ \\(eval at.*/, '');
const inferred = (between) => {
  const o = {};
  new Function('o', `o.a = ${between} null || function () { return new Error('x'); }`)(o);
  const { a } = o;
  return first(a()).includes('at o.a');
};
print(inferred(' '), inferred(' '.repeat(900)), inferred(' '.repeat(20000)), inferred('/*' + ' '.repeat(20000) + '*/'));
// (the target begins in front of what is read: `k` alone would be a wrong name)
const half = (target, between) => {
  const o = {};
  new Function('o', `${target.replace('-', between)} k: 0 || function () { return new Error('x'); } }`)(o);
  const { k } = o.a;
  return first(k()).replace(/^ *at /, '');
};
for (const target of ['o /*-*/ .a = {', 'o.a = { /*-*/']) {
  const names = new Set();
  for (let n = 940; n < 1000; n++) names.add(half(target, ' '.repeat(n)));
  print([...names].join());
}
const own = function own() { return new Error('x'); };
// (the text of a call `o.a()` tells the name too, the one of `o[key]()` does not)
const key = 'a';
const below = (n) => {
  let o = { a: own };
  for (let i = 0; i < n; i++) o = Object.create(o);
  return first(o[key]()).includes('[as a]');
};
print(below(1), below(20), below(70));
// Both names have the function: V8 takes its own one. At the end of a long chain only the text of the call tells one.
const both = (n) => {
  let o = { own, a: own };
  for (let i = 0; i < n; i++) o = Object.create(o);
  return first(o.a()).includes('[as a]');
};
print(both(20), both(70), both(10000));
";

#[test]
fn the_search_for_a_name_ends() {
    let want = "true true false false\no.a.k,eval\no.a.k,eval\ntrue true false\nfalse true true\n";
    assert_eq!(ep9rt(&[], FAR), want);
}

/// An error whose `name` reads the `stack` of a new one, to the end of the native stack: each text holds the one
/// below it, so a copy of the text at each level would take hours.
const CHAIN: &str = "
class Chain extends Error { get name() { return new Chain().stack; } }
print(new Chain().stack.split('\\n')[0]);
print(new Error('end').stack.split('\\n')[0]);
";

#[test]
fn errors_that_read_each_other_come_to_an_end() {
    let end = "<error: RangeError: Maximum call stack size exceeded>";
    assert_eq!(ep9rt(&[], CHAIN), format!("{end}\nError: end\n"));
}

/// The report of an error whose `stack` throws, or that nobody can read, still has the engine's text.
#[test]
fn a_report_needs_no_program_code() {
    for (code, want) in [
        (
            "Error.prepareStackTrace = () => { throw 1; }; throw new Error('m')",
            "Uncaught Error: m",
        ),
        (
            "const e = new Error('m'); Object.defineProperty(e, 'name', { get() { throw 1; } }); throw e",
            "Uncaught Error: m",
        ),
        (
            "Error.stackTraceLimit = 0; throw new TypeError('m')",
            "Uncaught TypeError: m",
        ),
        (
            "Error.stackTraceLimit = undefined; throw new TypeError('m')",
            "Uncaught TypeError: m",
        ),
        (
            "function f() { f(); } f()",
            "Uncaught RangeError: Maximum call stack size exceeded",
        ),
        (
            "Error.prepareStackTrace = function f() { return f(); }; throw new Error('m')",
            "Uncaught Error: m",
        ),
        (
            "Promise.reject(Object.assign(new Error('m'), { name: 'N' }))",
            "Uncaught N: m",
        ),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
            .args(["-e", code])
            .output()
            .expect("run ep9rt");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{code}: {stderr}");
        assert!(stderr.contains(want), "{code}: {stderr}");
    }
}

/// The report of an error whose `stack` the program made: its text, or the usual lines if it is no text.
#[test]
fn a_report_has_the_text_of_the_program() {
    let at = "    at [eval]:1:";
    for (code, want, frames) in [
        // `prepareStackTrace` gives a text with no frames, with some, and no text.
        (
            "Error.prepareStackTrace = (e) => 'CUSTOM ' + e.message; throw new Error('m')",
            "Uncaught Error: m\nCUSTOM m\n",
            false,
        ),
        (
            "Error.prepareStackTrace = (e) => 'Hm: ' + e.message; Promise.reject(new Error('m'))",
            "Uncaught Error: m\nHm: m\n",
            false,
        ),
        (
            "Error.prepareStackTrace = (_, sites) => sites; throw new Error('m')",
            "Uncaught Error: m\n",
            true,
        ),
        (
            "Error.prepareStackTrace = () => undefined; Promise.reject(new Error('m'))",
            "Uncaught Error: m\n",
            true,
        ),
        // The program puts a property of its own there, or takes it away.
        (
            "const e = new Error('m'); Object.defineProperty(e, 'stack', { value: 'MINE\\n    at x (y:1:2)' }); throw e",
            "Uncaught Error: m\nMINE\n    at x (y:1:2)\n",
            false,
        ),
        (
            "const e = new Error('m'); Object.defineProperty(e, 'stack', { value: 5 }); throw e",
            "Uncaught Error: m\n",
            false,
        ),
        (
            "const e = new Error('m'); delete e.stack; Promise.reject(e)",
            "Uncaught Error: m\n",
            false,
        ),
        (
            "const e = new Error('m'); e.stack = 'WRITTEN'; throw e",
            "Uncaught Error: m\nWRITTEN\n",
            false,
        ),
        // What is not changed: a later name, a message with lines like frames, a code.
        (
            "class E extends Error {} const e = new E('m'); e.name = 'E'; throw e",
            "Uncaught E: m\n",
            true,
        ),
        (
            "throw new Error('m\\n    at home')",
            "Uncaught Error: m\n    at home\n",
            true,
        ),
        (
            "require('fs').readFileSync({})",
            "Uncaught TypeError [ERR_INVALID_ARG_TYPE]: The",
            true,
        ),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
            .args(["-e", code])
            .output()
            .expect("run ep9rt");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{code}: {stderr}");
        assert!(stderr.contains(want), "{code}: {stderr}");
        assert_eq!(stderr.contains(at), frames, "{code}: {stderr}");
    }
}

/// The program's function runs in the report of a rejection: it can end the program, and then there is no report.
#[test]
fn an_exit_in_prepare_stack_trace() {
    for code in [
        "Error.prepareStackTrace = () => process.exit(5); Promise.reject(new Error('m'))",
        "Error.prepareStackTrace = () => process.exit(5); throw new Error('m')",
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
            .args(["-e", code])
            .output()
            .expect("run ep9rt");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!((out.status.code(), &*stderr), (Some(5), ""), "{code}");
    }
}

/// `console.trace` shows any value that the program's function gives, as `console.log` does.
#[test]
fn console_trace_shows_any_value() {
    let code = "
Error.prepareStackTrace = () => Symbol('q'); console.trace('a');
Error.prepareStackTrace = () => [1, 'b']; console.trace('a');
Error.prepareStackTrace = (e) => `text ${e.message}`; console.trace('c');
";
    let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
        .args(["-e", code])
        .output()
        .expect("run ep9rt");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr, "Symbol(q)\n[ 1, 'b' ]\ntext c\n");
    assert_eq!(out.status.code(), Some(0));
}
