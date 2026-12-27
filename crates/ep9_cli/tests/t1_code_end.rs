//! T1 code that ends (H38-Q4, `ep9_tier` `end.rs`) in programs with promises, proxies and `eval`: the
//! T1 result equals the T0 result, and the code memory filled up and was given back in between. Form N
//! (`Dispatch::Match`) and form T (`Dispatch::Sibling` on unix). The tests with a small cap are in
//! `ep9_tier` (`t1/tests/code_end.rs`).
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

use std::process::Command;

/// `churn(n)` makes and runs `n` new functions with a large cold part (about 40 KB of T1 code each).
/// 40 of them before and after a function give it chunks without the code of the script, which runs until
/// the end and holds its chunk.
const CHURN: &str = "
const none = { cold: 0 };
const cold = Array.from({ length: 200 }, (_, i) => 'o.p' + i).join('; ');
let made = 0;
function churn(n) {
  let r = 0;
  for (let i = 0; i < n; i++) {
    const f = (0, eval)('(function (o, x) { if (o.cold) { ' + cold + ' } return x + ' + made++ + '; })');
    r = (r + f(none, 1) + f(none, 2)) | 0;
  }
  return r;
}
";

/// Runs `src` with `flags`: its stdout and stderr.
fn run(flags: &[&str], src: &str) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(flags)
        .args(["-e", src])
        .output()
        .expect("ep9 runs");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert!(out.status.success(), "{flags:?}: {}: {stderr}", out.status);
    (stdout, stderr)
}

/// The field `name` of the `t1 ended ..` line of the report.
fn count(report: &str, name: &str) -> u64 {
    let line = report.lines().find(|l| l.contains("t1 ended="));
    line.and_then(|l| l.split(' ').find_map(|f| f.strip_prefix(name)))
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no {name} in {report}"))
}

/// T1 prints what T0 prints, in both forms, and rounds gave chunks back in the run. With `again` functions
/// got code again. (With no optimization the frame of the interpreter has 280 KB with old addresses in it:
/// they can hold the code, so it may never end.)
fn check(src: &str, again: bool) {
    let src = format!("{CHURN}{src}");
    let (want, _) = run(&["--tier=interpreter"], &src);
    assert!(want.starts_with("out "), "{want}");
    // A build with no optimization has no jumps between the handlers: a loop there ends the stack.
    let jumps = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(["--tier=interpreter", "--dispatch=sibling"])
        .args(["-e", "for (var i = 0; i < 1e5; i++);"])
        .output()
        .is_ok_and(|o| o.status.success());
    for dispatch in &["--dispatch=match", "--dispatch=sibling"][..1 + usize::from(jumps)] {
        let (got, report) = run(&["--force-tier=baseline", "--tier-report", dispatch], &src);
        assert_eq!(got, want, "{dispatch}");
        assert!(count(&report, "chunks=") > 0, "{dispatch}: {report}");
        // Each round but the first one gives back as much as it wants. So 65 functions wait, at the first one.
        // (A chunk can go when the next one in memory stays: its end is the entry of a function there.)
        let waited = count(&report, "later=");
        assert!(
            waited < 130 || cfg!(debug_assertions),
            "{dispatch}: {report}"
        );
        let some = count(&report, "again=") > 0;
        assert!(
            some || !again || cfg!(debug_assertions),
            "{dispatch}: {report}"
        );
    }
}

/// 4 async functions and 4 generators wait while their code ends. The resumes run their bytecode, and when
/// they are hot again they get new code. (An old word on the stack can hold the code of the one that ran
/// last, so there are 4, each in another chunk.)
#[test]
fn functions_wait_while_their_code_ends() {
    check(
        "let out = 0;
         let open;
         const gate = new Promise((r) => { open = r; });
         const add = (v) => { out = (out * 7 + v) | 0; };
         const w = [], g = [], its = [];
         const loop = 'for (let i = 0; i < n; i++) s = (s + i) | 0;';
         for (let k = 0; k < 4; k++) {
           churn(40);
           w.push((0, eval)(`(async function (x, n) {
             let s = x + ${k}; ${loop}
             for (let i = 0; i < 4; i++) { s = s * 3 + i; if (i === 1) await gate; else await null; }
             try { await Promise.reject(s); } catch (e) { return e | 0; }
           })`));
           g.push((0, eval)(`(function* (x, n) {
             let s = x + ${k}; ${loop}
             try { n = yield s; ${loop} yield s; } finally { s = s * 5 + 1; }
             return s | 0;
           })`));
           // Their code goes into the chunk of the 40 functions before them.
           for (let i = 0; i < 5; i++) { w[k](i, 3).then(add); its.push(g[k](i, 3)); its.at(-1).next(); }
         }
         out = churn(700);
         gate.then(async () => {
           its.forEach((it, i) => { add(it.next(i % 5 ? 3 : 500000).value); add(it.next().value); });
           for (let i = 0; i < 200; i++) out = (out * 5 + (await w[i & 3](i, i > 3 ? 3 : 500000))) | 0;
           print('out', out);
         });
         Promise.resolve().then(() => { out = (out + churn(700)) | 0; open(); });",
        true,
    );
}

/// A constructor has T1 code, and `new.target` is a proxy: reading its `prototype` runs JS after the
/// engine chose the T1 code and before it enters it. The code ends in between only if nothing on the
/// stack holds its function.
#[test]
fn a_getter_between_the_choice_and_the_entry_of_a_constructor() {
    check(
        "churn(40);
         class A { constructor(x) { this.x = x; } }
         class B extends A { constructor(x) { super(x); this.y = 1; } }
         for (let i = 0; i < 50; i++) new A(i);
         churn(40);
         let rounds = 0, r = 0;
         const target = (F) => new Proxy(F, {
           get(t, k, o) { if (k === 'prototype') { rounds++; r = (r + churn(700)) | 0; } return Reflect.get(t, k, o); },
         });
         // The first call of B: it runs in T0 and constructs A.
         const b = Reflect.construct(B, [5], target(B));
         const a = Reflect.construct(A, [6], target(A));
         if (!(b instanceof B) || !(a instanceof A) || rounds !== 2) throw new Error('wrong object');
         print('out', (r + b.x * 100 + b.y * 10 + a.x) | 0);",
        false,
    );
}

/// Rounds come while the code of generators and async functions is on the stack: below a `yield*` chain, in a
/// `finally` that a `return()` runs, and in a getter that is a generator function. That code stays. The code of
/// the ones that wait ends, and they go on in T0.
#[test]
fn generators_run_and_wait_while_code_ends() {
    check(
        "let out = 0;
         const add = (v) => { out = (out * 7 + v) | 0; };
         const make = (k) => (0, eval)(`({
           *leaf(n) { let s = ${k}; try { for (let i = 0; i < n; i++) { s = (s + churn(${k === 1 ? 300 : 1})) | 0; const v = yield s; s = (s * 3 + (v | 0)) | 0; } } finally { s = (s + churn(120)) | 0; add(s); } return s; },
           *over(n) { const r = yield* this.leaf(n); yield r ^ ${k}; },
           async wait(n) { let s = ${k}; for (let i = 0; i < n; i++) s = (s + churn(60) + (await s)) | 0; return s; },
           async *both(n) { let s = 0; for await (const v of this.over(n)) { s = (s + v + churn(20)) | 0; yield s; } },
         })`);
         const all = [];
         for (let k = 0; k < 4; k++) { churn(40); all.push(make(k)); }
         const its = all.flatMap((o) => [o.leaf(4), o.over(4), o.leaf(4)]);
         for (const it of its) add(it.next().value);
         add(churn(700));
         const got = Object.defineProperty({}, 'x', { get: all[1].leaf });
         for (let i = 0; i < 3; i++) for (const it of its) add(it.next(i).value | 0);
         for (const it of its) add(it.return(5).value);
         try { add(got.x.next().value); } catch (e) { add(e.message.length); }
         (async () => {
           const w = all.map((o) => o.wait(5)), b = all.map((o) => o.both(3));
           for (let i = 0; i < 5; i++) for (const it of b) add((await it.next()).value | 0);
           for (const v of await Promise.all(w)) add(v);
           print('out', out);
         })();",
        // They end soon after their code does, so none is hot again.
        false,
    );
}
