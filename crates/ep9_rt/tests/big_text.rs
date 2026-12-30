//! Texts near and above the longest string (2^29 - 24 code units): the error of node, not the end of the
//! process. The expected lines are those of node 24.22.1.
//!
//! A program here needs up to 2.5 GB, so this file has one test, which runs one program after the other, and
//! cargo runs no other test file beside it. Release only: a debug build takes minutes. The CI runs it with
//! `cargo test -p ep9_rt --release` (job `rt`, leg `release`).
#![cfg(not(debug_assertions))]

use std::path::Path;
use std::process::Command;

/// Stands before each program.
const HEAD: &str = "
const fs = require('node:fs'), path = require('node:path');
const M = 2 ** 29 - 24, S = 'x'.repeat(M);
const bad = (e) => console.log(e.name, String(e.code), e.message.length > 99 ? e.message.length : e.message);
const show = (f) => { try { console.log(f()); } catch (e) { bad(e); } };
const wait = (p) => p.then((m) => console.log(m.default), bad);
const file = (name, size) => {
  const f = path.join(__dirname, name);
  fs.writeFileSync(f, '');
  fs.truncateSync(f, size);
  return f;
};
";

const TOO_LONG: &str =
    "Error ERR_STRING_TOO_LONG Cannot create a string longer than 0x1fffffe8 characters";
const LENGTH: &str = "RangeError undefined Invalid string length";

/// The name, the program, its lines (`L`: [`LENGTH`], `T`: [`TOO_LONG`]).
const PROGRAMS: [(&str, &str, &[&str]); 8] = [
    (
        "the text of an error",
        "show(() => String(new Error(S)));
         show(() => `${Object.assign(new Error('m'), { name: S })}`);
         show(() => new Error(S.slice(6)) + '');
         show(() => String(new Error(S.slice(7))).length);
         show(() => String(new DOMException(S, S)));",
        &["L", "L", "L", "536870888", "L"],
    ),
    (
        "a source text of 256 MiB",
        "const long = '/*' + 'x'.repeat(2 ** 28) + '*/', run = eval;
         show(() => run(long + '/a(b)/.exec(\"ab\")[1] + 6 / 3'));
         show(() => { try { run(long + '(a = /(/) => a'); } catch (e) { return e.name; } });
         show(() => new Function('a', long + 'return /b/.test(a)')('ab'));
         show(() => run('(function f() {' + long + 'return 7 })')());
         show(() => new Function(' '.repeat(M - 27)).length);
         show(() => new Function(S, S, S, S).length);",
        &["b2", "SyntaxError", "true", "7", "L", "L"],
    ),
    (
        "long literals",
        "show(() => (0, eval)('\"\\ud800' + 'x'.repeat(2 ** 28) + '\"').length);
         show(() => (0, eval)('/' + 'x'.repeat(2 ** 27 + 1) + '/').source.length);",
        &["268435457", "134217729"],
    ),
    (
        "a file above the limit",
        "const json = { with: { type: 'json' } };
         show(() => require(file('a.cjs', M + 1)));
         show(() => require(file('b.json', M + 1)));
         file('c.mjs', M + 1);
         wait(import('./c.mjs'))
           .then(() => wait(import('./b.json', json)));",
        &["T", "T", "T", "T"],
    ),
    (
        "a syntax error in a long line",
        "fs.writeFileSync(path.join(__dirname, 'd.mjs'), '/*' + 'x'.repeat(2 ** 28) + '*/ a b');
         show(() => new (require('node:vm').Script)('/*' + 'x'.repeat(2 ** 28) + '*/ a b'));
         wait(import('./d.mjs'));",
        &["SyntaxError undefined Unexpected identifier 'b'"; 2],
    ),
    (
        "a long data: URL",
        "const json = { with: { type: 'json' } };
         wait(import('data:application/json,\"' + S.slice(24) + '\"', json))
           .then(() => wait(import('data:text/javascript,//' + '\\u4e2d'.repeat(6e7))));",
        &["L", "T"],
    ),
    (
        "a long request",
        "show(() => require('./' + S.slice(2)));
         show(() => require('node:' + S.slice(5)));
         show(() => require.resolve('./' + S.slice(2)));
         const Module = module.constructor;
         Module._resolveFilename = (name) => name.length;
         show(() => require.resolve(S));
         module.require = (name) => name.length + 1;
         show(() => require(S));
         fs.writeFileSync(path.join(__dirname, 'm.mjs'), 'export default (s) => import.meta.resolve(s)');
         wait(import(S).catch((e) => (console.log(e.name, e.code, e.message), import('./m.mjs'))).then((m) => m.default(S)));",
        &["L", "L", "L", "536870888", "536870889", "L", "L"],
    ),
    (
        "a long text for fetch",
        "show(() => new Headers({ a: '\\n x\\n' + S.slice(10) }));
         show(() => new Headers({ [S.slice(1) + ' ']: 'a' }));
         show(() => new Request('no scheme' + S.slice(9)));",
        &["L", "L", "L"],
    ),
];

#[test]
fn a_text_above_the_limit_is_an_error_of_the_program() {
    let dir = std::env::temp_dir().join(format!("ep9-rt-big-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let program = dir.join("program.cjs");
    let run = |entry: &Path| {
        let mut ep9rt = Command::new(env!("CARGO_BIN_EXE_ep9rt"));
        let out = ep9rt.arg(entry).output().expect("run ep9rt");
        let text = |b: &[u8]| String::from_utf8_lossy(&b[..b.len().min(2000)]).into_owned();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    };
    let mut wrong = Vec::new();
    for (name, code, lines) in PROGRAMS {
        std::fs::write(&program, format!("{HEAD}{code}\n")).expect("a program");
        let lines = lines.iter().map(|line| match *line {
            "L" => format!("{LENGTH}\n"),
            "T" => format!("{TOO_LONG}\n"),
            line => format!("{line}\n"),
        });
        let want = (Some(0), lines.collect::<String>(), String::new());
        let got = run(&program);
        if got != want {
            wrong.push(format!("{name}: {got:?}"));
        }
    }
    let big = dir.join("big.js");
    let size = (1 << 29) - 23;
    let made = std::fs::File::create(&big).and_then(|f| f.set_len(size));
    made.expect("a big file");
    let (status, _, error) = run(&big);
    if status != Some(2) || !error.contains("longer than 0x1fffffe8 characters") {
        wrong.push(format!("the entry: {status:?} {error}"));
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
