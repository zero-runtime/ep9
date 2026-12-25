//! Classes with default constructors, and the constructs with short paths: the default constructor of a
//! derived class makes no frame of its own (`ep9_vm/src/construct_ic.rs`, PAST-DEFAULTS), one with
//! instance fields makes its frame at the place after `super(...)`, and a bound class and
//! `Reflect.construct` push the frame of the constructor at once (`ep9_vm/src/interp/slow/call.rs`).
//!
//! Each script of `default_constructors/` runs with the fast paths on and off, with feedback vectors from
//! the first call and from the usual one, and with a collection at every allocation. Every run prints the
//! lines of the `.txt` file: those of the engine that ran the bytecode of each default constructor. node
//! 24 prints the same but for the texts of some errors and, in `stack`, for 2 kinds of stack lines: it leaves
//! out the classes up to new.target for an Error object itself, and it names a derived constructor (V4) that
//! returns with no `super(...)`.
//!
//! | Script | What |
//! |---|---|
//! | chain | the arguments, new.target, the prototype and the own keys of 1 to 4 levels |
//! | changed | another `[[Prototype]]` of a class between 2 constructs: each kind of constructor and each value that is none |
//! | during | the same from inside a constructor, a field and an argument |
//! | hosts | `extends` of Map, Set, Array, TypeError, Promise, Object and Boolean |
//! | fields | the order of the initializers of default constructors with fields, a throw in one, a base that returns an object |
//! | stack | the stack text: a default constructor without fields has a line if `new` or `Reflect.construct` names it, for each kind of base and for the errors of a construct |
//! | stack_ways | the same for each way to such a constructor: a Proxy, a bound function, `super(...)` in an arrow function, `new` of the own parent, a wide `super(...)`, an error after its frame is gone |
//! | stack_change | the stack text after the running constructor gave the classes other prototypes: it is the one of the construct |
//! | stack_deep | the stack text of chains of 16, 17 and 20 default constructors, with and without classes with fields between |
//! | bound | bound classes and functions, also bound twice, as a new.target and with a Proxy |
//! | reflect | `Reflect.construct` with every kind of list, its errors, and the order of its reads |
//! | full | a full stack below each kind of construct, and chains of 3000 and 40 classes |
//! | unusual | a parent that no construct passes: a Proxy, a bound function, a method; a `prototype` that changes; `Reflect.construct` and bound functions of a class with fields and of one with a builtin parent |
//! | usual | a `new F` whose object comes from the heap (`construct_usual`; with a collection at each allocation it is each one), and each way out of it |
//! | realms | classes, parents, a new.target and `Reflect.construct` of 2 realms: whose TypeError and ReferenceError it is |
//!
//! `each_site_counts_as_with_frames`: the feedback facts of the sites are those of the engine that made a
//! frame for each class.

use std::cell::RefCell;

use ep9_facts::{CallFacts, SlotFacts};
use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{Args, Cx, ExecOptions, Feedback, Isolate, IsolateConfig, JsResult, Local};

thread_local! {
    static OUT: RefCell<String> = const { RefCell::new(String::new()) };
}

fn print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = Vec::new();
    for v in args.iter() {
        parts.push(cx.to_rust_string(v)?);
    }
    OUT.with(|o| *o.borrow_mut() += &(parts.join(" ") + "\n"));
    Ok(Local::undefined())
}

/// `otherRealm(code)`: the global object of a new realm that ran the script `code`.
fn other_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let code = cx.to_rust_string(args.get(0))?;
    let opts = SourceOpts::script(Strictness::Sloppy);
    let unit = ep9_frontend::compile(&code, opts, CompileOptions::default())
        .expect("the realm script compiles");
    let global = cx.create_realm()?;
    cx.with_realm(global, |cx| cx.run_script(unit, "realm.js").map(|_| ()))?;
    Ok(global.into())
}

/// What `src` prints with the fast paths `on` or off. `eager`: a feedback vector at the first call.
/// `stress`: a collection at each allocation. On a big stack: a debug build has no tail calls.
fn run(src: &'static str, on: bool, eager: bool, stress: bool) -> String {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let opts = SourceOpts::script(Strictness::Sloppy);
            let unit = ep9_frontend::compile(src, opts, CompileOptions::default())
                .expect("the script compiles");
            let mut config = IsolateConfig {
                heap: HeapConfig {
                    gc_stress: u32::from(stress),
                    verify_after_gc: stress,
                    zap: stress,
                    ..HeapConfig::default()
                },
                builtins: Some(&ep9_builtins::TABLE),
                ..IsolateConfig::default()
            };
            if eager {
                config.feedback_threshold = 0;
            }
            let mut iso = Isolate::new(config).expect("an isolate");
            iso.register_host_function("print", 1, print);
            iso.register_host_function("otherRealm", 1, other_realm);
            OUT.with(|o| o.borrow_mut().clear());
            let r = iso.with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                cx.run_script(unit, "test.js").map(|_| ())
            });
            // The switch is keyed by the isolate: leave no key behind.
            let _ = iso.with_cx(|cx| {
                cx.set_human_fast_paths(true);
                Ok(())
            });
            iso.collect_garbage();
            iso.verify_heap().expect("a valid heap");
            let end = r.err().map_or(String::new(), |e| e.message);
            OUT.with(|o| core::mem::take(&mut *o.borrow_mut())) + &end
        })
        .expect("a thread")
        .join()
        .expect("no panic")
}

/// Every run of `src` prints `want`.
fn check(src: &'static str, want: &str, stress: &[bool]) {
    for on in [true, false] {
        for eager in [true, false] {
            for &stress in stress {
                let got = run(src, on, eager, stress);
                assert_eq!(got, want, "fast paths {on}, eager {eager}, stress {stress}");
            }
        }
    }
}

/// 1 test for each script.
macro_rules! scripts {
    ($($name:ident $stress:expr;)*) => {$(
        #[test]
        fn $name() {
            check(
                include_str!(concat!("default_constructors/", stringify!($name), ".js")),
                include_str!(concat!("default_constructors/", stringify!($name), ".txt")),
                $stress,
            );
        }
    )*};
}

scripts! {
    chain &[false, true];
    changed &[false, true];
    during &[false, true];
    hosts &[false, true];
    fields &[false, true];
    stack &[false, true];
    stack_ways &[false, true];
    stack_change &[false, true];
    stack_deep &[false, true];
    bound &[false, true];
    reflect &[false, true];
    // (No collection at each allocation: each one walks the full stack.)
    full &[false];
    unusual &[false, true];
    usual &[false, true];
    realms &[false, true];
}

/// More constructors than the table of first shapes has, each with a site of its own (`construct_usual`).
#[test]
fn many_constructors() {
    use std::fmt::Write;
    let mut src = String::from("const all = [");
    for i in 0..600 {
        let _ = write!(
            src,
            "(() => {{ function F(a) {{ this.a = a; this.n = {i}; }} class G {{ m = {i}; }} return (a) => [new F(a), new F(a + 1), new G()]; }})(),"
        );
    }
    src += "]; let sum = 0, bad = 0;
        for (let k = 0; k < 4; k++) for (let i = 0; i < 600; i++) {
            const [o, p, q] = all[i](k), P = Object.getPrototypeOf; sum += o.n + o.a + p.a + q.m;
            if (P(o) !== P(p) || P(o) === P(q) || !(q instanceof q.constructor) || q.m !== i || Object.keys(o).join() !== 'a,n') bad++;
        }
        print(sum, bad);";
    // 4 rounds of 0 to 599 twice, 600 * 2 * (0 + 1 + 2 + 3) and 600 * 4.
    check(
        src.leak(),
        &format!("{} 0\n", 4 * 2 * 179_700 + 7200 + 2400),
        &[false],
    );
}

/// The records of the construct sites of the functions `names` of the script `src`, after a run with the
/// fast paths `on` or off.
fn sites(src: &'static str, names: &'static [&'static str], on: bool) -> Vec<(String, CallFacts)> {
    let opts = SourceOpts::script(Strictness::Sloppy);
    let unit =
        ep9_frontend::compile(src, opts, CompileOptions::default()).expect("the script compiles");
    let config = IsolateConfig {
        builtins: Some(&ep9_builtins::TABLE),
        feedback_threshold: 0,
        ..IsolateConfig::default()
    };
    let exec = ExecOptions::default().feedback(Feedback::FULL);
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    let u = unit.clone();
    let r = iso.with_cx_checkpoint(|cx| {
        cx.set_human_fast_paths(on);
        let r = cx.run_script(u, "test.js").map(|_| ());
        cx.set_human_fast_paths(true);
        r
    });
    assert!(r.is_ok(), "{:?}", r.err().map(|e| e.message));
    let facts = ep9_vm::abi::export_facts(&iso, &unit.content_hash()).expect("the unit is loaded");
    let id = |name: &str| {
        let named = |f: &ep9_bytecode::Function| {
            f.name
                .is_some_and(|n| unit.strings[n.index()] == ep9_bytecode::UnitString::new(name))
        };
        unit.functions.iter().position(named).expect("the function") as u32
    };
    let mut out = Vec::new();
    for name in names {
        for (key, record) in facts.records() {
            if key.function == id(name)
                && let SlotFacts::Call(c) = record
            {
                out.push((String::from(*name), c.clone()));
            }
        }
    }
    out
}

#[test]
fn each_site_counts_as_with_frames() {
    // Classes with a parent in Rust, with fields and with neither. Each function has 1 construct. `G` and `J`
    // make more objects than the TLAB has room for, and `J` gets another parent now and then.
    const SRC: &str = "class M extends Map {} class N extends M {} class A {} class B extends A {}
        class MF extends Map { f = 1; } class NF extends M { f = 1; } class BF extends B { f = 1; }
        class S extends M { constructor() { super(); } }
        const K = B.bind(null), H = M.bind(null);
        function m() { return new M(); } function n() { return new N(); } function b() { return new B(); }
        function mf() { return new MF(); } function nf() { return new NF(); } function bf() { return new BF(); }
        function s() { return new S(); } function k() { return new K(); } function h() { return new H(); }
        function map() { return new Map(); } function mega(C) { return new C(); }
        function spread(l) { return new M(...l); }
        for (let i = 0; i < 40; i++) { m(); n(); b(); mf(); nf(); bf(); s(); k(); h(); map(); mega(i & 1 ? M : N); spread([]); }
        class P { constructor(x) { this.x = x; } } class Q { constructor(x) { this.y = x; } }
        class G extends P { constructor(x) { super(x); this.g = 1; } } class J extends P { constructor(x) { super(x); this.j = 1; } }
        for (let i = 0; i < 20000; i++) {
            if (i % 1000 === 0) Object.setPrototypeOf(J, i % 2000 ? Q : P);
            const g = new G(i), j = new J(i);
            if (g.x !== i || (i % 2000 < 1000 ? j.x : j.y) !== i || Object.getPrototypeOf(j) !== J.prototype) throw new Error('object ' + i);
        }";
    const NAMES: &[&str] = &[
        "m", "n", "b", "mf", "nf", "bf", "s", "k", "h", "mega", "spread", "map", "S", "MF", "NF",
        "BF", "G", "J",
    ];
    let test = || {
        let (on, off) = (sites(SRC, NAMES, true), sites(SRC, NAMES, false));
        assert_eq!(on, off);
        let counts: Vec<_> = on.iter().map(|(n, c)| (n.as_str(), c.count)).collect();
        // The site of a constructor in Rust has no record: `new Map()`, and the `super(...)` of MF.
        let want = NAMES.iter().map(|&n| match n {
            "map" | "MF" => (n, 0),
            "G" | "J" => (n, 20000),
            _ => (n, 40),
        });
        assert_eq!(counts, want.collect::<Vec<_>>());
    };
    let thread = std::thread::Builder::new().stack_size(256 << 20);
    thread
        .spawn(test)
        .expect("a thread")
        .join()
        .expect("equal records");
}
