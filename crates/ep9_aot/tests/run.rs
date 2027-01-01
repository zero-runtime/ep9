//! The facts of the step beside those of a run in T0, for one small program for each rule of the layouts
//! and of the kinds. So a change of the VM that moves a field shows here and not as a slow unit.

mod common;

use ep9_aot::compare::{Verdict, compare};
use ep9_vm::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig};

/// Runs the script in T0, compares, and gives the numbers of places that are right and that have no fact. No
/// place may be wrong.
fn judge(name: &str, text: &str) -> (usize, usize) {
    let l = common::script(text);
    let config = IsolateConfig {
        dispatch: Dispatch::Match,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    let exec = ExecOptions::build_default().feedback(Feedback::FULL);
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    let unit = l.units[0].clone();
    let hash = unit.content_hash();
    iso.with_cx(|cx| cx.run_script(unit, "a.js").map(|_| ()))
        .unwrap_or_else(|e| panic!("{name}: {e:?}"));
    let run = ep9_vm::abi::export_facts(&iso, &hash).expect("the facts of the run");
    let link = &l.facts.snapshots[0];
    let (mut right, mut missing) = (0, 0);
    for p in compare(link, &run) {
        let (f, s) = (p.key.function, p.key.slot);
        match p.verdict {
            Verdict::Right => right += 1,
            Verdict::Wide => {}
            Verdict::Missing if p.kind == "load built-in" => {}
            Verdict::Missing => {
                println!("{name}: no {}: {:?}", p.kind, run.get(f, s));
                missing += 1;
            }
            Verdict::Wrong => panic!(
                "{name}: {}\n run:  {:?}\n link: {:?}",
                p.kind,
                run.get(f, s),
                link.get(f, s)
            ),
        }
    }
    (right, missing)
}

/// (name, the least number of right places, the most with no fact, program)
const PROGRAMS: &[(&str, usize, usize, &str)] = &[
    ("literal", 3, 0, "const o = { a: 1, b: 2.5, c: 'x' }; const n = o.a + 1, t = o.b; o.a = 7;"),
    ("empty literal", 3, 0, "const o = {}; o.a = 1; o.b = 2; const x = o.a + o.b;"),
    (
        "class with fields",
        8, 0,
        "class P { z = 3; constructor(x, y) { this.x = x; this.y = y; } sum() { return this.x + this.y + this.z; } }
         let t = 0; for (let i = 0; i < 20; i++) { const p = new P(i, i * 2); t += p.sum(); }",
    ),
    (
        "class with a base",
        9, 0,
        "class A { constructor(a) { this.a = a; } get() { return this.a; } }
         class B extends A { constructor(a, b) { super(a); this.b = b; } both() { return this.get() + this.b; } }
         let t = 0; for (let i = 0; i < 20; i++) t += new B(i, 0.5).both();",
    ),
    (
        "a field that comes late",
        5, 0,
        "class P { constructor(x) { this.x = x; } mark() { this.m = 1; return this; } }
         let t = 0; for (let i = 0; i < 20; i++) { const p = new P(i).mark(); t += p.m + p.x; }",
    ),
    // The store on `P.prototype` has no fact: the step gives no place in a prototype object to a line that adds.
    (
        "a constructor function",
        5, 1,
        "function P(x) { this.x = x; this.n = null; } P.prototype.get = function () { return this.x; };
         let t = 0; for (let i = 0; i < 20; i++) t += new P(i).get();",
    ),
    (
        "arrays",
        8, 0,
        "const a = [1, 2, 3], d = [0.5, 1.5], s = ['x']; let t = 0;
         for (let i = 0; i < a.length; i++) { t += a[i]; a[i] = i; } t += d[0]; const u = s[0];",
    ),
    (
        "typed arrays",
        4, 0,
        "const f = new Float64Array(8); for (let i = 0; i < f.length; i++) f[i] = i / 2; let t = 0; t += f[3];",
    ),
    (
        "math",
        6, 0,
        "let t = 0; for (let i = 0; i < 9; i++) t += Math.sqrt(i) + Math.floor(i / 2) + Math.max(i, 2.5) + Math.PI;",
    ),
    ("iterator", 4, 0, "let t = 0; const m = new Map([['a', 1]]); for (const [k, v] of m) t += v; for (const x of [1, 2]) t += x;"),
    ("strings", 4, 0, "let h = 0; const s = 'hello'; for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0; const t = s + h;"),
    ("holes", 4, 0, "const a = [1, , 2]; function f(x) { return [x, , 'a']; } f(1); f(2); const b = [], c = [[1, , 2], [3]];"),
    (
        "accessors in a literal",
        16, 0,
        "function make(k) { return { get early() { return this.a; }, a: k, b: 2.5, get mid() { return 5; }, set mid(v) { this.a = v; }, c: 'x' }; }
         function read(o) { return o.b + o.c + o.a; } function get(o) { return o.mid + o.early; } function put(o) { o.b = 1; o.mid = 3; }
         let t = ''; for (let i = 0; i < 9; i++) { const o = make(i); t += read(o); t += get(o); put(o); }",
    ),
    (
        "accessors of a class",
        8, 0,
        "class P { constructor(v) { this.v = v; } get twice() { return this.v * 2; } set twice(x) { this.v = x; } add(x) { return this.v + x; } }
         let t = 0; for (let i = 0; i < 9; i++) { const p = new P(i); t += p.add(p.twice); p.twice = 1; t += p.v; }",
    ),
    // The step does not follow the key, so no line that it knows calls the 6 functions.
    (
        "a table of functions",
        21, 4,
        "const table = {
           a: (m) => { class P { constructor(x) { this.x = x; this.n = 1; } sum() { return this.x + this.n; } } m.make = (k) => new P(k).sum(); },
           b: (m) => { const o = { p: 1.5, q: 2 }; m.b = o.p * o.q; }, c: (m) => { m.c = 1; }, d: (m) => { m.d = 1; }, e: (m) => { m.e = 1; }, f: (m) => { m.f = 1; } };
         function load(k) { const m = {}; table[k](m); return m; }
         let t = 0; for (const k of ['a', 'b', 'c', 'd', 'e', 'f']) { const m = load(k); if (m.make) for (let i = 0; i < 9; i++) t += m.make(i); }",
    ),
    ("closures", 4, 0, "function add(n) { return (x) => x + n; } const f = add(2); let t = 0; for (let i = 0; i < 9; i++) t = f(t);"),
];

#[test]
fn the_step_says_what_a_run_sees() {
    for (name, least, most, text) in PROGRAMS {
        let (right, missing) = judge(name, text);
        println!("{name}: {right} right, {missing} with no fact");
        assert!(right >= *least, "{name}: only {right} places are right");
        assert!(missing <= *most, "{name}: {missing} places have no fact");
    }
}
