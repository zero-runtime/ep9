//! The work of the step grows with the bytecode and not faster (rule A3).

mod common;

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use ep9_aot::{LinkFacts, LinkOptions, LinkUnit, link};
use ep9_bytecode::VerifiedUnit;

/// Classes that call each other, names that all of them use, and one namespace with all of them.
fn program(classes: usize) -> String {
    let mut s = String::from("const all = {};\n");
    for i in 0..classes {
        let next = (i * 7 + 1) % classes;
        let _ = write!(
            s,
            "class C{i} {{ constructor(a) {{ this.a = a; this.own{i} = a * 2; this.list = [a]; if (a > 3) this.late = 1; }}
               add(x) {{ this.list.push(x); this.a = (this.a + x) | 0; return this.other(x) + this.own{i}; }}
               other(x) {{ return x > 0 ? new C{next}(x - 1).add(x - 1) : this.a; }} }}
             all.c{i} = new C{i}({i}); all.c{i}.add(3);\n"
        );
    }
    s
}

fn run(unit: &VerifiedUnit, budget: Duration) -> (LinkFacts, f64) {
    let list = [LinkUnit {
        unit,
        imports: Vec::new(),
    }];
    let start = Instant::now();
    let facts = link(&list, 0, &LinkOptions { budget });
    let bytes: usize = unit.functions.iter().map(|f| f.bytecode.len()).sum();
    (facts, start.elapsed().as_secs_f64() * 1e9 / bytes as f64)
}

/// The time for a byte at 20 times the size stays within 4 times: a step that is quadratic is at 20. The wide
/// limit is for a busy machine; `examples/scale.rs` measures.
#[test]
fn the_time_for_a_byte_does_not_grow() {
    let budget = Duration::from_secs(600);
    let small = ep9_frontend::compile_module(&program(25)).expect("a module");
    let large = ep9_frontend::compile_module(&program(500)).expect("a module");
    let least = |unit: &VerifiedUnit, times: usize| {
        (0..times)
            .map(|_| run(unit, budget).1)
            .fold(f64::INFINITY, f64::min)
    };
    let (a, b) = (least(&small, 5), least(&large, 2));
    assert!(
        b < 4.0 * a,
        "{a:.0} ns for a byte of a small program, {b:.0} ns of a large one"
    );
}

/// A program that takes too long gets the facts of the rounds so far.
#[test]
fn the_end_of_the_budget_gives_facts_and_no_error() {
    let unit = ep9_frontend::compile_module(&program(300)).expect("a module");
    let (facts, _) = run(&unit, Duration::ZERO);
    let r = &facts.report;
    assert_eq!((r.rounds, r.complete, r.late), (1, false, true));
    assert!(facts.report.records > 1000, "{:?}", facts.report);
    assert!(
        facts.snapshots[0]
            .clone()
            .validate(&unit)
            .expect("the facts of the unit")
            .1
            .is_empty()
    );
}

/// Runs the step on `text` in a thread of its own: a step with no end fails here and does not hang.
fn in_time(name: &'static str, text: String) -> LinkFacts {
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let unit = ep9_frontend::compile_script(&text, ep9_frontend::Strictness::Sloppy);
        let _ = done.send(run(&unit.expect("a script"), Duration::from_secs(600)).0);
    });
    match wait.recv_timeout(Duration::from_secs(60)) {
        Ok(facts) => facts,
        Err(e) => panic!("{name}: {e}"),
    }
}

/// Two mixins, each with the class of the other one above it.
#[test]
fn a_circle_of_classes_has_an_end() {
    let facts = in_time(
        "mixins",
        "const f = (Base) => A(B(Base)), g = (Base) => B(A(Base)); \
         const A = (P) => class X extends P { m1() { return 1; } }, B = (P) => class Y extends P { m2() { return 2; } }; \
         f(outside()); g(outside()); function outside() { return globalThis[String(Date.now())] || Object; } \
         function read(o) { return o.m1; } read(globalThis.q); read(JSON.parse('{}'));"
            .into(),
    );
    assert!(facts.report.complete, "{:?}", facts.report);
}

/// `apply` in the list of its own arguments, and `call` with a spread list of itself.
#[test]
fn built_in_functions_that_call_themselves_have_an_end() {
    let facts = in_time(
        "apply",
        "function g(x) { return x; } const p = g.apply, l = [p, p]; l[1] = l; try { p.apply(p, l); } catch (e) {} \
         const c = g.call, a = [c, c, c, c, c]; try { c.call(...a); } catch (e) {} \
         function two(x) { return x + 1; } c.call(two, null, 1); c.call.call(two, null, 1);"
            .into(),
    );
    assert!(facts.report.complete, "{:?}", facts.report);
}

/// A constructor calls 60 methods, each of them calls 60 others, 6 deep: 60 to the power of 6 ways.
#[test]
fn a_constructor_with_many_ways_through_its_methods_takes_no_power_of_time() {
    const WAYS: usize = 60;
    let mut s = String::from("class T { constructor() { this.a = 1;");
    let calls = |s: &mut String, level: usize| {
        for i in 0..WAYS {
            let _ = write!(s, " this.m{level}_{i}();");
        }
    };
    calls(&mut s, 0);
    s += " }\n";
    for level in 0..5 {
        for i in 0..WAYS {
            let _ = write!(s, "m{level}_{i}() {{");
            calls(&mut s, level + 1);
            s += " }\n";
        }
    }
    for i in 0..WAYS {
        let _ = writeln!(s, "m5_{i}() {{ this.f{i} = 1; }}");
    }
    s += "}\nnew T();";
    assert!(in_time("tree", s).report.complete);
}

/// Each `Object.values(big)` looks at a part of a large object only.
#[test]
fn a_large_object_costs_a_line_no_more_than_a_part_of_it() {
    let mut s = String::from("const big = {");
    for i in 0..20_000 {
        let _ = write!(s, "k{i}: {i},");
    }
    s += "};\n";
    s += &"Object.values(big);\n".repeat(10_000);
    assert!(in_time("values", s).report.complete);
}

/// A unit from a file can name any cell: the step makes as many cells as the module has exports.
#[test]
fn a_cell_with_a_high_number_makes_no_cells() {
    let unit = ep9_frontend::compile_module("export let a = 1; export let b = a + 1; print(b);");
    let mut unit = unit.expect("a module").into_inner();
    let records = unit.module_records.as_mut().expect("a module");
    records.local_export_entries[0].cell = 1_000_000;
    let unit = ep9_bytecode::verify(unit).expect("a unit that keeps the rules");
    let (facts, _) = run(&unit, Duration::from_secs(600));
    assert!(facts.report.cells < 1000, "{:?}", facts.report);
}

/// Many local bounded array accumulations and many loops stay linear without quadratic blowup.
#[test]
fn many_self_adds_and_loops_scale_linearly() {
    let mut s = String::from("const N = 100;\n");
    for i in 0..400 {
        let _ = writeln!(
            s,
            "function f{i}(u) {{ const a = []; for (let k = 0; k < N; k++) a.push(0); \
             for (let k = 0; k < N; k++) {{ for (let j = 0; j < 20; j++) a[k] = a[k] + (j % u); }} \
             return a[0]; }} f{i}(7);"
        );
    }
    let facts = in_time("self_adds", s);
    assert!(facts.report.complete, "{:?}", facts.report);
}

/// Many sequential counted loops and disjoint exception handlers in one function stay O((L + H) log H).
#[test]
fn many_loops_and_handlers_in_one_function_scale_linearly() {
    let mut s = String::from("function f(g) { let t = 0;\n");
    for _ in 0..4000 {
        s += "for (let i = 0; i < 2; i++) t += i; try { g(); } catch (e) {}\n";
    }
    s += "return t; } f(() => {});";
    let facts = in_time("loops_and_handlers", s);
    assert!(facts.report.complete, "{:?}", facts.report);
}

/// Deeply nested counted loops stay bounded in `loop_heads` without exhausting the link budget.
#[test]
fn deeply_nested_loops_stay_within_budget() {
    let depth = 80;
    let mut s = String::from("function deep() { let t = 0;\n");
    for d in 0..depth {
        let _ = writeln!(s, "for (let i{d} = 0; i{d} < 2; i{d}++) {{");
    }
    for _ in 0..500 {
        s += "t = (t + 1) | 0;\n";
    }
    for _ in 0..depth {
        s += "}\n";
    }
    s += "return t; }\nfunction main() { let x = 0; for (let i = 0; i < 10; i++) x += i; return x; }\nmain();";
    let unit = ep9_frontend::compile_script(&s, ep9_frontend::Strictness::Sloppy).expect("script");
    let (facts, _) = run(&unit, Duration::from_secs(5));
    assert!(!facts.report.late, "{:?}", facts.report);
}
