//! The random programs of `tests/whole.rs` as ES modules that print: `tools/aot-gate/random.mjs` runs them in each
//! mode of the engine. The same seed gives the same program.
//!
//! ```text
//!  random_programs <folder> <first seed> <count>      <folder>/<kind>-<seed>.mjs
//!
//!  the function of the seed, its helpers and the 3 prototypes
//!  400 calls with the arguments of the training ; then the other arguments, one after the other, 3 times each
//!  after each group a line: the results, and what is left in the objects
//!
//!  each 10th seed from 4 on: arrays that lose and get elements at their start, in the loop that reads and writes
//!  them; each 10th from 9 on is a program over typed arrays: the one that `ep9_tier` `tests/t2_random.rs` runs
//! ```
#![forbid(unsafe_code)]

#[path = "../tests/common/mod.rs"]
mod common;
#[path = "../../ep9_tier/tests/common/views.rs"]
mod views;

use std::fmt::Write as _;
use std::process::ExitCode;

use common::check::A;
use common::programs;

/// The argument `a` as an expression that makes it new.
fn js(a: &A) -> String {
    let fields = |list: &[(&str, A)]| {
        let mut text = String::new();
        for (name, value) in list {
            let _ = write!(text, "o.{name} = {}; ", js(value));
        }
        text
    };
    let numbers = |list: &[f64]| {
        let list: Vec<String> = list.iter().map(f64::to_string).collect();
        list.join(", ")
    };
    match a {
        A::N(n) if n.to_bits() == (-0.0_f64).to_bits() => "-0".into(),
        A::N(n) if n.is_nan() => "NaN".into(),
        A::N(n) if n.is_infinite() => if *n > 0.0 { "Infinity" } else { "-Infinity" }.into(),
        A::N(n) => format!("{n}"),
        A::S(s) => format!("{s:?}"),
        A::U | A::Hole | A::F(_) | A::Acc(_) | A::Same(_) => "undefined".into(),
        A::Null => "null".into(),
        A::B(b) => b.to_string(),
        A::L(list) => format!("[{}]", numbers(list)),
        A::Frozen(list) => format!("Object.freeze([{}])", numbers(list)),
        A::K(_, list) => {
            let list: Vec<String> = list
                .iter()
                .map(|a| {
                    if matches!(a, A::Hole) {
                        String::new()
                    } else {
                        js(a)
                    }
                })
                .collect();
            // A hole at the end needs its comma.
            format!("[{},]", list.join(", "))
        }
        A::O(list) => format!(
            "((o) => {{ {}return o; }})(Object.create(null))",
            fields(list)
        ),
        A::P(list) => format!(
            "((o) => {{ {}return o; }})(Object.create(First))",
            fields(list)
        ),
        A::Q(list) | A::R(list) => {
            format!(
                "((o) => {{ {}return o; }})(Object.create(Second))",
                fields(list)
            )
        }
        A::Proto => "First".into(),
        A::Symbol => "Symbol.for('s')".into(),
        A::Big(n) => format!("{}n", "9".repeat(*n as usize)),
    }
}

/// `[a, b, ..]` of one call. An argument that is the same Value as one before it takes that one.
fn call(args: &[A]) -> String {
    let mut text = String::from("(() => { const a = []; ");
    for (i, arg) in args.iter().enumerate() {
        let value = match arg {
            A::Same(at) => format!("a[{at}]"),
            other => js(other),
        };
        let _ = write!(text, "a[{i}] = {value}; ");
    }
    text + "return a; })"
}

/// What the text of a program needs around it.
const WORLD: &str = "\
const Second = { a(q) { return q; }, c(q) { return q; } };
const First = Object.create(Second);
const show = (v) => typeof v === 'bigint' ? v + 'n' : typeof v === 'symbol' ? v.toString() : Object.is(v, -0) ? '-0' :
  typeof v === 'object' && v !== null ? (Array.isArray(v) ? '[' + Array.from({ length: v.length }, (_, i) => i in v ? show(v[i]) : '-') + ']' :
  '{' + Object.keys(v).map((k) => k + ':' + (v[k] === v ? 'self' : show(v[k]))) + '}') : typeof v === 'function' ? 'function' : String(v);
globalThis.gx = 5; globalThis.gy = 0.5; globalThis.gz = 'g';
";

/// The module: the functions of the program stand in its text, so a unit has their code.
fn program(kind: &str, text: &str, train: &[&[A]], more: &[&[A]]) -> String {
    let mut out = format!("// {kind}\n{WORLD}{text}\n");
    let has = |name: &str| text.contains(&format!("function {name}("));
    for name in ["h0", "h1", "h2", "in_h"] {
        // (`in_h` stands inside of `m`, and the others call it by its name.)
        if name == "in_h" || !has(name) {
            let _ = writeln!(out, "function {name}(p) {{ return p; }}");
        }
    }
    let name = |n: &str, other: &str| {
        if has(n) {
            n.to_string()
        } else {
            other.to_string()
        }
    };
    let _ = writeln!(
        out,
        "Object.defineProperty(First, 'v', {{ configurable: true, get: {}, set: {} }});\n\
         Object.defineProperty(First, 'r', {{ configurable: true, get: {} }});",
        name("get_v", "() => 9"),
        name("set_v", "() => {}"),
        name("get_r", "() => 9"),
    );
    for (object, key, function) in [
        ("First", "a", "any_a"),
        ("First", "b", "any_b"),
        ("Second", "a", "far_a"),
        ("Second", "c", "far_c"),
    ] {
        if has(function) {
            let _ = writeln!(out, "{object}.{key} = {function};");
        }
    }
    out += "const f = g();\n";
    out += "function group(name, make, times) {\n  let last = '', same = 0;\n  for (let n = 0; n < times; n++) {\n    const a = make(); let line;\n    try { line = show(f(...a)); } catch (e) { line = e instanceof Error ? e.name + ': ' + e.message : 'threw ' + show(e); }\n    try { line += ' | ' + a.map(show).join(' '); } catch (e) { line += ' | ' + e.name; }\n    line += ' | ' + [gx, gy, gz].map(show);\n    if (line === last) same++; else { if (same) console.log('  and', same, 'more'); console.log(name + ':', line); last = line; same = 0; }\n  }\n  if (same) console.log('  and', same, 'more');\n}\n";
    for (i, args) in train.iter().enumerate() {
        let _ = writeln!(
            out,
            "group('train {i}', {}, {});",
            call(args),
            400 / train.len()
        );
    }
    for (i, args) in more.iter().enumerate() {
        let _ = writeln!(out, "group('other {i}', {}, 3);", call(args));
        let _ = writeln!(out, "group('train again', {}, 20);", call(train[0]));
    }
    out
}

/// The module of `seed` with queues: `shift`, `unshift` and `splice` move the start of the store of an array of up
/// to 3,000 elements, inside of the hot loop over it and around that loop.
fn queues(seed: u64) -> String {
    const LENGTHS: &[&str] = &[
        "0", "1", "3", "40", "100", "101", "102", "300", "1000", "1022", "1500", "3000",
    ];
    const OF: &[&str] = &["i", "i * 0.5", "i + 0.25", "i % 7 === 3 ? 's' + i : i"];
    const WORK: &[&str] = &[
        "s += +q[i] || 0;",
        "q[i] = q[i] * 0.5 + i;",
        "q[i] = i | 0;",
        "s = (s * 31 + q[i]) | 0;",
        "q[i] = u[i >> 1];",
        "u[i & 63] = q[i];",
        "if (q[i] > 9) s++;",
        "s += q.length;",
        "t[i & 15] = q[i];",
        "s += t[i & 15];",
        "q[i] = q[q.length - 1 - i];",
    ];
    const MOVE: &[&str] = &[
        "q.shift();",
        "s += +q.shift() || 0;",
        "q.push(q.shift());",
        "q.unshift(i);",
        "q.unshift(0.5, s % 9);",
        "q.unshift(q.pop());",
        "q.splice(0, 1);",
        "q.splice(0, 3);",
        "q.splice(1, 1);",
        "q.splice(2, 1, i, 0.25);",
        "q.splice(-1, 1);",
        "q.splice(q.length >> 1, 2);",
        "q.pop();",
        "turn(q, i);",
        "q.length = Math.max(0, q.length - 2);",
    ];
    const WHEN: &[&str] = &[
        "i === 5",
        "(i & 15) === 3",
        "(i & 63) === 7 && r > 2",
        "i === 0",
        "r === 9 && i < 4",
    ];
    let mut state = (seed ^ 0x0E0E).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut pick = |from: &[&'static str]| -> &'static str {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        from[(((state >> 32) * from.len() as u64) >> 32) as usize]
    };
    let mut out = String::from(
        "// queues\n\
         const mk = (n, of) => { const a = []; for (let i = 0; i < n; i++) a.push(of(i)); return a; };\n\
         const hash = (a) => { let h = a.length; for (let i = 0; i < a.length; i++) { const v = a[i]; h = (Math.imul(h, 31) + (typeof v === 'number' ? v * 4 : typeof v === 'string' ? v.length : 7)) | 0; } return h; };\n\
         function turn(q, v) { q.push(v); return q.shift(); }\n",
    );
    for f in 0..3 {
        let (before, after) = (pick(&["", MOVE[0], MOVE[3], MOVE[9]]), pick(MOVE));
        let _ = writeln!(
            out,
            "function f{f}(q, u, t, n) {{\n  let s = 0;\n  for (let r = 0; r < n; r++) {{\n    let i = r;\n    {before}\n    \
             for (let i = 0; i < q.length && i < 400; i++) {{\n      {} {}\n      if ({}) {{ {} }}\n      {}\n    }}\n    {after}\n    \
             if (q.length > 3200) q.length = 1100;\n    if (q.length < 4) for (let i = 0; i < 120; i++) q.push({});\n  }}\n  return s;\n}}",
            pick(WORK),
            pick(WORK),
            pick(WHEN),
            pick(MOVE),
            pick(WORK),
            pick(OF),
        );
    }
    let mut array = || format!("mk({}, (i) => {})", pick(LENGTHS), pick(OF));
    let arrays = [array(), array(), array()].join(", ");
    let t = ["new Float64Array(16)", "new Int32Array(16)"][(seed / 10 % 2) as usize];
    let _ = writeln!(
        out,
        "const A = [{arrays}], t = {t};\n\
         for (let r = 0; r < 12; r++) for (const f of [f0, f1, f2]) {{\n  let line;\n  \
         try {{ line = String(f(A[r % 3], A[(r + 1) % 3], t, 12)); }} catch (e) {{ line = e.name + ': ' + e.message; }}\n  \
         console.log(f.name, line, A.map(hash).join(), hash(t));\n}}"
    );
    out
}

fn write(folder: &str, kind: &str, seed: u64, text: &str) -> Result<(), ExitCode> {
    let path = format!("{folder}/{kind}-{seed}.mjs");
    std::fs::write(&path, text).map_err(|e| {
        eprintln!("random_programs: {path}: {e}");
        ExitCode::from(2)
    })
}

fn main() -> ExitCode {
    match make() {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => code,
    }
}

fn make() -> Result<(), ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, first, count] = args.as_slice() else {
        eprintln!("usage: random_programs <folder> <first seed> <count>");
        return Err(ExitCode::from(2));
    };
    let (Ok(first), Ok(count)) = (first.parse::<u64>(), count.parse::<u64>()) else {
        eprintln!("random_programs: the seed and the count are numbers");
        return Err(ExitCode::from(2));
    };
    for seed in first..first.saturating_add(count) {
        // A script that ends with its log, so a module prints it.
        if seed % 10 == 9 {
            let text = views::script(seed);
            let last = text.rfind("out.join").expect("the last line of the script");
            let text = format!("{}console.log(out.join('\\n'));\n", &text[..last]);
            write(folder, "views", seed, &text)?;
            continue;
        }
        if seed % 10 == 4 {
            write(folder, "queues", seed, &queues(seed))?;
            continue;
        }
        let (kind, text, train, more) = match seed % 5 {
            0 => (
                "source",
                programs::source(seed),
                programs::TRAIN,
                programs::MORE,
            ),
            1 => (
                "objects",
                programs::objects(seed),
                programs::train_objects(seed),
                programs::MORE_OBJECTS,
            ),
            2 => (
                "leaves",
                programs::leaves(seed),
                programs::train_objects(seed),
                programs::MORE_OBJECTS,
            ),
            _ => (
                "methods",
                programs::methods(seed),
                programs::train_methods(seed),
                programs::MORE_METHODS,
            ),
        };
        write(folder, kind, seed, &program(kind, &text, train, more))?;
    }
    Ok(())
}
