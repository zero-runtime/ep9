//! The front half against the small T0 of `common/t0.rs`: the same result, the same calls and the same
//! cells, in every way in which a graph can leave (`common/check.rs`).
//!
//! | Test | About |
//! |---|---|
//! | `the_corner_cases_of_*` | each operator on the numbers at the edges of int32 and double |
//! | `*_programs` | loops, calls, handlers, arrays, fields, contexts |

mod common;

use common::check::{A, A::*, Trained, check, trained};
use ep9_facts::ElementsKind;
use ep9_opt::ir::{Graph, Op, Repr};

/// The numbers at the edges.
const EDGES: [f64; 25] = [
    0.0,
    -0.0,
    1.0,
    -1.0,
    2.0,
    3.0,
    -7.0,
    31.0,
    32.0,
    33.0,
    0.5,
    -1.5,
    46_341.0,
    2_147_483_647.0,
    -2_147_483_647.0,
    -2_147_483_648.0,
    2_147_483_648.0,
    -2_147_483_649.0,
    4_294_967_295.0,
    4_294_967_296.0,
    9_007_199_254_740_993.0,
    -1e19,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NAN,
];

/// Trains `src` on each list, and compares the graph with T0 on each pair of the edges.
fn edges(src: &str, training: &[&[&[A]]], unary: bool) {
    for train in training {
        trained(src, 1, train, |t| {
            let (g, passed) = t.graph();
            for x in EDGES {
                for y in if unary { &EDGES[..1] } else { &EDGES[..] } {
                    let args = [N(x), N(*y)];
                    t.same(&g, &passed.sync, &t.right(&args), None, &String::new);
                }
            }
            for other in [U, Null, B(true), S("12"), S(""), O(&[]), L(&[])] {
                for args in [[other, N(1.0)], [N(1.0), other]] {
                    t.same(&g, &passed.sync, &t.right(&args), None, &String::new);
                }
            }
        });
    }
}

const NOTHING: &[&[A]] = &[];
const INTS: &[&[A]] = &[&[N(7.0), N(7.0)]];
const OVERFLOW: &[&[A]] = &[
    &[N(2_147_483_647.0), N(2_147_483_647.0)],
    &[N(-2_147_483_648.0), N(-1.0)],
    &[N(1.0), N(3.0)],
    &[N(-1.0), N(0.0)],
];
const DOUBLES: &[&[A]] = &[&[N(0.5), N(1.5)], &[N(1.0), N(2.0)]];
const STRINGS: &[&[A]] = &[&[S("a"), N(1.0)]];
const TRAINING: &[&[&[A]]] = &[NOTHING, INTS, OVERFLOW, DOUBLES, STRINGS];

#[test]
fn the_corner_cases_of_the_binary_operators() {
    for op in ["+", "-", "*", "/", "%", "|", "^", "&", "<<", ">>", ">>>"] {
        let src = format!("function f(a, b) {{ return a {op} b; }}");
        edges(&src, TRAINING, false);
        // The result is used as a number, as an int32 and as a value.
        let src = format!("function f(a, b) {{ var c = a {op} b; return c * 2 + (c | 0); }}");
        edges(&src, TRAINING, false);
    }
}

#[test]
fn the_corner_cases_of_the_constant_operands() {
    for op in ["+", "-", "*", "/", "%", "|", "^", "&", "<<", ">>", ">>>"] {
        for k in [
            "0",
            "1",
            "2",
            "7",
            "31",
            "32",
            "(-1)",
            "0.5",
            "(-2147483648)",
        ] {
            let src = format!("function f(a) {{ return a {op} {k}; }}");
            edges(&src, TRAINING, true);
        }
    }
}

#[test]
fn the_corner_cases_of_the_unary_operators() {
    for e in [
        "-a", "+a", "~a", "!a", "a++", "++a", "a--", "--a", "a >>> 0", "-(-a)", "!!a",
    ] {
        let src = format!("function f(a) {{ return {e}; }}");
        edges(&src, TRAINING, true);
        let src = format!("function f(a) {{ var b = {e}; return b + 1 | a; }}");
        edges(&src, TRAINING, true);
    }
}

#[test]
fn the_corner_cases_of_the_compares() {
    for op in ["<", ">", "<=", ">=", "==", "!=", "===", "!=="] {
        let src = format!("function f(a, b) {{ return a {op} b; }}");
        edges(&src, TRAINING, false);
        let src = format!("function f(a, b) {{ if (a {op} b) return 1; return a; }}");
        edges(&src, TRAINING, false);
        for k in ["0", "null", "undefined", "true", "-1"] {
            let src = format!("function f(a) {{ return a {op} {k} ? 1 : 2; }}");
            edges(&src, TRAINING, true);
        }
    }
    for e in [
        "a && b",
        "a || b",
        "a ?? b",
        "a ? b : 3",
        "!a && !b",
        "!(a < b) || a > b",
    ] {
        let src = format!("function f(a, b) {{ return {e}; }}");
        edges(&src, TRAINING, false);
    }
}

/// The number of nodes of `g` in a loop that `f` takes.
fn in_loops(g: &Graph, f: impl Fn(&Op) -> bool) -> usize {
    let a = ep9_opt::ir::analysis::Analysis::new(g);
    g.order()
        .filter(|&n| a.depth(g.node(n).block) > 0 && f(&g.node(n).op))
        .count()
}

fn steps(g: &Graph) -> usize {
    g.order()
        .filter(|&n| {
            matches!(
                g.node(n).op,
                Op::Step { .. } | Op::StepBranch { .. } | Op::CallAny | Op::LeaveT0
            )
        })
        .count()
}

fn with_graph(src: &str, train: &[&[A]], f: impl FnOnce(&Trained<'_>, &Graph)) {
    trained(src, 1, train, |t| {
        t.check(train);
        let (g, _) = t.graph();
        f(t, &g);
    });
}

#[test]
fn number_programs() {
    let sum = "function f(n) { var s = 0; for (var i = 0; i < n; i++) s = s + i; return s; }";
    check(
        sum,
        &[&[N(5.0)]],
        &[&[N(0.0)], &[N(-1.0)], &[N(2.5)], &[S("3")], &[U]],
    );
    let nest = "function f(n) { var s = 0; for (var i = 0; i < n; i++) for (var j = i; j < n; j++) { if (j === 3) continue; s = s + (i ^ j); } return s; }";
    check(nest, &[&[N(5.0)]], &[&[N(0.0)], &[N(1.0)], &[N(4.0)]]);
    let swap = "function f(a, b) { for (var i = 0; i < 5; i++) { var t = a; a = b; b = t; } return a - b; }";
    check(
        swap,
        &[&[N(5.0), N(9.0)]],
        &[&[N(0.5), N(9.0)], &[S("a"), N(1.0)]],
    );
    let mixed = "function f(n) { var x = 1; for (var i = 0; i < n; i++) { if (i & 1) x = x * 0.5; else x = x + 1; } return x; }";
    check(mixed, &[&[N(7.0)]], &[&[N(0.0)], &[N(3.0)]]);
    let until =
        "function f(n) { var i = 0; do { i = i + 1; if (i > 6) break; } while (i < n); return i; }";
    check(until, &[&[N(5.0)]], &[&[N(0.0)], &[N(100.0)]]);
    let first = "function f(n) { while (n > 3) n = n - 1; return n; }";
    check(first, &[&[N(9.0)]], &[&[N(0.0)], &[N(8.5)], &[S("7")]]);
    let twice = "function f(a) { var b = a | 0, c = a | 0; if (a > 1) b = c; return b + c; }";
    check(twice, &[&[N(5.0)], &[N(1.5)]], &[&[N(-0.0)], &[N(1e300)]]);
}

/// What random programs found, as they were.
#[test]
fn programs_that_were_wrong() {
    const P: A = L(&[1.0, 2.0, 3.0, 4.0]);
    const Q: A = L(&[0.5, 1.5, 2.5]);
    const E: A = O(&[("x", N(5.0)), ("y", N(6.0))]);
    let programs = [
        // `hoist` took an operation from above a call in the pre-header (rule V5).
        "function f(a, b, p, q, o) { var i = 0; o.x = id(p[i & 3]) * 3; for (var i = 0; i < 4; i++) { p[(1 | p[0]) & 3] = p[0 & 3] % 1; } return a - b; }",
        // A phi of int32 that is one constant kept its form.
        "function f(a, b, p, q, o) { var x = 0, y = 1, i = 0; a = q[0]; if (q[0] !== (q[0] + i)) { o.x = 7; } else { for (var j = 0; j < 4; j++) { if ((b * i) <= (1 % q[0])) break; y = ((-1 ? i : q[0]) >= (i + x) ? (0 % x) : (x ^ p[i & 3])); y++; } p[0] = 5; if ((p[1] | p[0]) === 0.5) { p[b & 3] = y + 1; } else { b++; } } try { for (var j = 0; j < 4; j++) { o.x = 1 / (0 + i); x++; } } catch (e) { x = 1; } return x + y * 3 + a - b; }",
        // A phi of int32 took a Value that its inputs had checked.
        "function f(a, b, p, q, o) { var x = 0, y = 1, i = 0; if ((b & 0) && (0.5 / p[1])) { a = (0.5 - i) + (q[0] + b); for (var j = 0; j < 4; j++) { b = b; y++; if ((p[1] * p[i & 3]) > (-1 >> p[0])) continue; } o.x = p[(b / 0) & 3]; } else { p[1] = p[i & 3]; a = ((q[0] * o.x) << (p[0] | 0)); x = p[(b | 0) & 3]; } p[(p[i & 3] >> b) & 3] = a; return x + y * 3 + a - b; }",
    ];
    for src in programs {
        check(
            src,
            &[&[N(3.0), N(5.0), P, Q, E]],
            &[&[N(0.5), N(-2.0), P, Q, E], &[N(3.0), N(5.0), Q, P, E]],
        );
    }
}

/// A boolean that is used below a call (rule V5): the inputs of its compare are not in the state of
/// the call, so the test below must read the boolean, not make the compare again.
#[test]
fn a_boolean_across_a_call() {
    let programs = [
        "function f(a, b) { var t = a < b; id(1); return !t; }",
        "function f(a, b) { var t = a < b; id(1); return t ? 1 : 2; }",
        "function f(a, b) { var t = !(a < b); id(1); if (t) return 1; return 2; }",
        "function f(a, b) { var t = !(a < b); id(1); return !t; }",
        "function f(a, b) { var t = !(a - 1 < b * 2); id(1); if (!t) return 1; return t; }",
        "function f(a, b) { var t = a === b; if (id(a) == b) return !t; return t; }",
        "function f(a, b) { var n = 0; for (var i = 0; i < 4; i++) { var t = !(a + i < b); id(i); if (t) n++; if (!t) n += 2; } return n; }",
        // The phi of a boolean starts with a constant: the state of the loop entry has the same one.
        "function f(a, b) { var s = false, n = 0; for (var i = 0; i < 4; i++) { n += b * 2; id(s); s = i + a < b; } return s ? n : -n; }",
    ];
    let args: &[&[A]] = &[
        &[N(1.0), N(3.0)],
        &[N(3.0), N(1.0)],
        &[N(2.0), N(2.0)],
        &[N(0.5), N(1.5)],
        &[N(f64::NAN), N(1.0)],
    ];
    for src in programs {
        for train in [&args[..3], &args[3..4], &[]] {
            check(src, train, args);
        }
    }
}

/// `x` is `null` where the loop starts, and the loop never ran: its slot says int32 (or "never"). The
/// phi must not get a form that `null` has not.
#[test]
fn a_loop_that_never_ran_starts_with_null() {
    for body in [
        "for (var i = 0; i < a; i++) x *= 1;",
        "try { for (var i = 0; i; i++) x *= 1; } finally {}",
        "for (var i = 0; i < a; i++) { x = x - 1; id(x); }",
    ] {
        for start in ["null", "undefined", "true", "'s'", "0.5"] {
            let src = format!("function f(a) {{ var x = {start}; {body} return x; }}");
            check(&src, &[&[N(0.0)]], &[&[N(0.0)], &[N(2.0)]]);
            // Rule B8: no check that leaves for certain, also not above the loop.
            with_graph(&src, &[&[N(0.0)]], |_, g| {
                let bad = |n: ep9_opt::ir::NodeId| {
                    let node = g.node(n);
                    let input = node.ins.first().and_then(|&v| g.const_value(v));
                    node.op == Op::CheckInt32 && input.is_some_and(|v| !g.values.is_int32(v))
                };
                assert!(!g.order().any(bad), "{src}\n{g}");
            });
        }
    }
}

/// `x` and `z` are phis of the loop that are one constant in the end, and the loop never ran. The phi of
/// `y` holds a check of each. It has a form that the constant has not, so it must not become the constant.
#[test]
fn a_phi_of_checks_that_leave() {
    for start in ["undefined", "null", "true", "'s'", "0.5", "7"] {
        for op in ["-", "*", "|", "<"] {
            let src = format!(
                "function f(n) {{ var x = {start}, z = {start}, y = 0, s = 0; for (var i = 0; i < n; i++) {{ x = x; z = z; if (i & 1) {{ s = x - 1; y = x; }} else {{ s = z - 1; y = z; }} s = y {op} s; }} return s; }}"
            );
            check(&src, &[&[N(0.0)]], &[&[N(0.0)], &[N(3.0)]]);
        }
    }
}

/// The second round of `build`: a jump on a loop phi is no step.
#[test]
fn loop_phis_from_parameters() {
    let gcd = "function f(a, b) { while (b) { var t = a % b; a = b; b = t; } return a; }";
    with_graph(gcd, &[&[N(48.0), N(18.0)]], |t, g| {
        assert_eq!(steps(g), 0, "{g}");
        assert_eq!(in_loops(g, |op| *op == Op::CheckInt32), 0, "{g}");
        t.check(&[
            &[N(7.0), N(0.0)],
            &[N(7.5), N(2.0)],
            &[N(-4.0), N(2.0)],
            &[U, U],
        ]);
    });
    let found = "function f(n) { var found = false, i = 0; while (!found) { i++; if (i * i > n) found = true; } return i; }";
    with_graph(found, &[&[N(50.0)]], |t, g| {
        assert_eq!(steps(g), 0, "{g}");
        t.check(&[&[N(0.0)], &[N(-3.5)]]);
    });
    let down = "function f(n) { var s = 0; while (n--) s += n; return s; }";
    with_graph(down, &[&[N(6.0)]], |t, g| {
        assert_eq!(steps(g), 0, "{g}");
        t.check(&[&[N(0.0)], &[N(1.0)]]);
    });
    // The first value of the inner loop is the phi of the outer one.
    let inner = "function f(n) { var s = 0; for (var i = 0; i < 3; i++) { while (n > 4) n = n - 1; n = n + 2; s = s + n; } return s; }";
    with_graph(inner, &[&[N(9.0)]], |t, g| {
        assert_eq!(steps(g), 0, "{g}");
        assert_eq!(in_loops(g, |op| *op == Op::CheckInt32), 0, "{g}");
        t.check(&[&[N(0.0)], &[N(4.5)], &[Null]]);
    });
    // The value that comes back is a string.
    let string =
        "function f(n) { var i = 0; while (n > 1) { n = i ? 'x' : 5; i = i + 1; } return n; }";
    check(string, &[&[N(9.0)]], &[&[N(0.0)], &[S("2")]]);
}

#[test]
fn call_programs() {
    let calls = "function f(a, b) { var x = a + 1; id(x); id(a, b); return x + id(b) + a; }";
    check(
        calls,
        &[&[N(5.0), N(6.0)]],
        &[&[N(0.5), S("t")], &[N(2_147_483_647.0), N(1.0)]],
    );
    let looped =
        "function f(n) { var s = 0; for (var i = 0; i < n; i++) s = s + id(i * 2); return s; }";
    check(looped, &[&[N(4.0)]], &[&[N(0.0)], &[N(1.5)]]);
    // The int32 of `a` is checked above a loop with a call, and used in it.
    let kept = "function f(a, n) { var s = a + 1; for (var i = 0; i < n; i++) { s = s + a; id(s); } return s + a; }";
    check(
        kept,
        &[&[N(4.0), N(3.0)]],
        &[&[N(0.5), N(2.0)], &[N(4.0), N(0.0)]],
    );
    let many = "function f(a, b, c) { return id(a, b, c) + id(c, b, a) + id(); }";
    check(many, &[&[N(4.0), N(3.0), N(2.0)]], &[&[N(4.0), S("p"), U]]);
    let constants = "function f(a) { id('k'); var s = 'k' + a; id(s); return s === 'k1'; }";
    check(constants, &[&[N(1.0)]], &[&[N(2.0)]]);
    let missing = "function f(a) { id(a); return nothing(a); }";
    check(missing, &[&[N(1.0)]], &[]);
}

#[test]
fn handler_programs() {
    let caught = "function f(a) { var x = 1; try { x = a + 1; boom(x); x = 9; } catch (e) { return e + x; } return x; }";
    check(caught, &[&[N(1.0)]], &[&[N(0.5)], &[S("s")]]);
    let looped = "function f(n) { var s = 0; for (var i = 0; i < n; i++) { try { s = s + i; if (i === 2) boom(s); s = s + 1; } catch (e) { s = s + e * 100; } } return s; }";
    check(looped, &[&[N(5.0)]], &[&[N(2.0)], &[N(0.0)]]);
    let last = "function f(a) { var x = 0; try { x = id(a) + 1; if (x > 3) return x; x = x * 2; } finally { id(x); x = 7; } return x; }";
    check(last, &[&[N(1.0)], &[N(5.0)]], &[&[N(0.5)], &[S("s")]]);
    let out = "function f(a) { var x = a * 2; if (x > 4) throw x; return x; }";
    check(out, &[&[N(1.0)], &[N(5.0)]], &[&[N(2.5)], &[U]]);
}

#[test]
fn array_programs() {
    let sum =
        "function f(a) { var s = 0; for (var i = 0; i < a.length; i++) s = s + a[i]; return s; }";
    let ints = L(&[1.0, 2.0, 3.0, 4.0]);
    let doubles = L(&[1.5, 2.0, -0.5]);
    let more: &[&[A]] = &[
        &[L(&[])],
        &[doubles],
        &[K(ElementsKind::HoleyElements, &[N(1.0), Hole, N(2.0)])],
        &[K(ElementsKind::PackedElements, &[N(1.0), S("b"), N(2.0)])],
        &[Frozen(&[1.0, 2.0])],
        &[S("abc")],
        &[O(&[("length", N(2.0))])],
        &[N(4.0)],
    ];
    check(sum, &[&[ints]], more);
    check(sum, &[&[doubles]], more);
    check(sum, &[&[ints], &[doubles]], more);

    let store = "function f(a, v) { for (var i = 0; i < a.length; i++) a[i] = v; return a[0]; }";
    for train in [
        [ints, N(7.0)],
        [doubles, N(0.5)],
        [ints, N(0.5)],
        [ints, S("s")],
    ] {
        check(
            store,
            &[&train],
            &[
                &[ints, N(1.0)],
                &[ints, N(1.5)],
                &[ints, U],
                &[doubles, N(3.0)],
                &[doubles, S("x")],
                &[Frozen(&[1.0, 2.0]), N(3.0)],
                &[K(ElementsKind::HoleyInt32, &[N(1.0), Hole]), N(3.0)],
                &[K(ElementsKind::PackedElements, &[N(1.0), U]), N(3.0)],
            ],
        );
    }
    let update = "function f(a, b) { for (var i = 1; i < a.length; i++) { a[i] = a[i - 1] * 0.5 + b[i]; b[i] += 1; } return a[1]; }";
    for train in [[doubles, doubles], [ints, doubles], [doubles, ints]] {
        check(
            update,
            &[&train],
            &[
                &[doubles, ints],
                &[ints, ints],
                &[doubles, L(&[1.0])],
                &[L(&[]), U],
            ],
        );
    }
    let same = "function f(a, v) { var b = a; for (var i = 0; i < 3; i++) { a[i] = v; b[i] = b[i] + 1; } return a[2]; }";
    check(
        same,
        &[&[doubles, N(0.5)]],
        &[&[doubles, S("x")], &[ints, N(2.0)], &[ints, N(0.5)]],
    );
    let grown = "function f(a, n) { for (var i = 0; i < n; i++) a[i] = i; return a.length; }";
    check(grown, &[&[L(&[]), N(5.0)]], &[&[doubles, N(2.0)]]);
    let edges = "function f(a, i) { return a[i]; }";
    check(
        edges,
        &[&[ints, N(1.0)]],
        &[
            &[ints, N(-1.0)],
            &[ints, N(4.0)],
            &[ints, N(1.5)],
            &[ints, S("1")],
            &[ints, S("length")],
            &[ints, N(-0.0)],
            &[U, N(0.0)],
        ],
    );
}

/// A call and a step throw away what the graph knows about an array.
#[test]
fn arrays_that_change_under_the_loop() {
    let ints = L(&[1.0, 2.0, 3.0, 4.0]);
    let doubles = L(&[1.5, 2.0, -0.5]);
    for (call, more) in [("spoil", U), ("grow", N(1.0)), ("id", N(2.0))] {
        let src = format!(
            "function f(a, k) {{ var s = 0; for (var i = 0; i < 3; i++) {{ s = s + a[i]; if (i === k) {call}(a); s = s + a[0] + a.length; }} return s; }}"
        );
        for train in [ints, doubles] {
            check(
                &src,
                &[&[train, more]],
                &[&[train, N(1.0)], &[train, N(0.0)], &[train, N(9.0)]],
            );
        }
    }
    let kind = "function f(a, v) { var x = a[0]; a[1] = v; var y = a[0]; a[2] = 'x'; return x + y + a[0]; }";
    check(
        kind,
        &[&[ints, N(1.0)]],
        &[&[ints, N(0.5)], &[doubles, N(1.0)]],
    );
}

/// A load, something that changes the memory, and the same load again: in line, by another name of the
/// array, by a step, and in a loop.
#[test]
fn loads_that_must_run_again() {
    let ints = L(&[1.0, 2.0, 3.0, 4.0]);
    let doubles = L(&[1.5, 2.0, -0.5]);
    for src in [
        "function f(a, v) { var x = a[0]; a[0] = v; return x + a[0]; }",
        "function f(a, v) { var b = a, x = a[0]; b[0] = v; return x + a[0]; }",
        "function f(a, v) { var x = a[0]; if (v > 1) a[0] = v; return x + a[0]; }",
        "function f(a, v) { var n = a.length; a[n] = v; return n + a.length; }",
        "function f(a, v) { var x = a[0]; for (var i = 0; i < 3; i++) { x = x + a[0]; a[0] = v + i; } return x; }",
        "function f(a, v) { var x = 0; for (var i = 0; i < 3; i++) { x = x + a[0]; a[i] = v; } return x; }",
        "function f(a, v) { var x = 0, b = a; for (var i = 0; i < 3; i++) { for (var j = 0; j < 2; j++) x = x + a[1]; b[1] = v + i; } return x; }",
    ] {
        for train in [[ints, N(7.0)], [doubles, N(0.5)], [ints, N(0.5)]] {
            check(
                src,
                &[&train],
                &[&[ints, N(2.0)], &[doubles, N(3.0)], &[ints, S("x")]],
            );
        }
    }
    // No step is between the load and the call.
    let call =
        "function f(a, g) { var x = a[0], n = a.length; g(a); return x + n + a[0] + a.length; }";
    for array in [ints, doubles] {
        for native in ["spoil", "grow", "id", "boom"] {
            check(call, &[&[array, F("id")]], &[&[array, F(native)]]);
        }
    }
    let context =
        "function g() { var c = 1; function f(a) { var x = c; c = a; return x + c; } return f; }";
    let looped = "function g() { var c = 1; function f(a) { var x = c; for (var i = 0; i < 3; i++) { x = x + c; c = a + i; } return x; } return f; }";
    for src in [context, looped] {
        trained(src, 2, &[&[N(1.0)]], |t| t.check(&[&[N(1.0)], &[N(0.5)]]));
    }
}

/// `Elements` reads the elements cell once for all rounds, so no store of the loop may replace a cell of its
/// form (rule H6 of `pass::hoist`). The evaluator does not see a stale cell.
#[test]
fn the_elements_cell_is_read_once_only_where_it_stays() {
    let doubles = L(&[1.5, 2.5, 3.5]);
    let general = K(ElementsKind::PackedElements, &[N(1.0), S("s"), U]);
    let cells = |src: &str, train: &[&[A]]| {
        trained(src, 1, train, |t| {
            t.check(train);
            let (g, _) = t.graph();
            let all = |op: &Op| matches!(op, Op::Elements { .. });
            assert_eq!(in_loops(&g, all), 0, "{g}");
            g.order().filter(|&n| all(&g.node(n).op)).count()
        })
    };
    let scale =
        "function f(a, b) { for (var i = 0; i < 3; i++) { a[i] = a[i] * 0.5; b[i] = a[i]; } }";
    assert_eq!(cells(scale, &[&[doubles, doubles]]), 2);
    // `b` can be `a`, and the value can be a string.
    let any =
        "function f(a, b, v) { for (var i = 0; i < 3; i++) { a[i] = a[i] * 0.5; b[i] = v; } }";
    assert_eq!(cells(any, &[&[doubles, general, S("s")]]), 0);
    assert_eq!(
        cells(
            any,
            &[&[doubles, general, S("s")], &[doubles, doubles, N(0.5)]]
        ),
        0
    );
    // The site has seen both forms: the address says which one it is.
    let both = "function f(a) { var s = 0; for (var i = 0; i < 3; i++) s = s + a[i]; return s; }";
    assert_eq!(cells(both, &[&[doubles], &[L(&[1.0, 2.0, 3.0])]]), 1);
    // Values: a store of an int32 keeps the cell, one of any number may change it to doubles.
    let ints = L(&[1.0, 2.0, 3.0]);
    let sum = "function f(a, b, v) { var s = 0; for (var i = 0; i < 3; i++) { s = s + a[i]; b[i] = i | 0; } return s; }";
    assert_eq!(cells(sum, &[&[ints, ints, U]]), 2);
    let sum = "function f(a, b, v) { var s = 0; for (var i = 0; i < 3; i++) { s = s + a[i]; b[i] = v * 0.5; } return s; }";
    assert_eq!(cells(sum, &[&[ints, ints, N(4.0)]]), 0);
    // A store that may grow the array.
    let push =
        "function f(a, b, v) { for (var i = 0; i < 3; i++) { b[b.length] = a[i]; } return b; }";
    assert_eq!(cells(push, &[&[doubles, L(&[0.5]), U]]), 0);
    // The cell of the inner loop is read above the outer one.
    let nest = "function f(a) { var s = 0; for (var i = 0; i < 3; i++) for (var j = 0; j < 3; j++) s = s + a[j]; return s; }";
    assert_eq!(cells(nest, &[&[doubles]]), 1);
    // But not where the outer loop has a store of any value.
    let outer = "function f(a, b, v) { var s = 0; for (var i = 0; i < 3; i++) { for (var j = 0; j < 3; j++) s = s + a[j]; b[0] = v; } return s; }";
    trained(outer, 1, &[&[doubles, general, S("s")]], |t| {
        t.check(&[&[doubles, general, S("t")], &[doubles, doubles, N(0.5)]]);
        let (g, _) = t.graph();
        assert_eq!(
            in_loops(&g, |op| matches!(op, Op::Elements { .. })),
            1,
            "{g}"
        );
    });
}

#[test]
fn field_programs() {
    let p = O(&[("x", N(1.0)), ("y", N(2.0)), ("z", N(3.0)), ("w", N(0.5))]);
    let q = O(&[("y", N(1.0)), ("x", N(2.0))]);
    let sum = "function f(o, n) { var s = 0; for (var i = 0; i < n; i++) s = s + o.x + o.z * o.w; return s; }";
    let more: &[&[A]] = &[
        &[q, N(2.0)],
        &[U, N(1.0)],
        &[U, N(0.0)],
        &[S("s"), N(1.0)],
        &[L(&[1.0]), N(1.0)],
    ];
    check(sum, &[&[p, N(3.0)]], more);
    check(sum, &[&[p, N(3.0)], &[q, N(1.0)]], more);
    let call = "function f(o) { var a = o.x; spoil(o); return a + o.x; }";
    check(call, &[&[p]], &[&[q]]);
    let store = "function f(o) { var a = o.x; o.x = a + 1; o.q = 1; return a + o.x + o.q; }";
    check(store, &[&[p]], &[&[q], &[O(&[])], &[N(1.0)]]);
    let length = "function f(o) { return o.length; }";
    check(
        length,
        &[&[L(&[1.0, 2.0])]],
        &[&[S("abc")], &[p], &[L(&[0.5])]],
    );
    let array = "function f(a) { return a[0].x + a[1].x; }";
    let two = K(
        ElementsKind::PackedElements,
        &[
            O(&[("x", N(1.0)), ("y", N(2.0))]),
            O(&[("x", N(4.0)), ("y", N(2.0))]),
        ],
    );
    check(array, &[&[two]], &[&[L(&[1.0, 2.0])]]);
}

/// The function in a function reads the contexts of the small T0.
#[test]
fn context_programs() {
    let runs: &[&[A]] = &[&[N(1.0)], &[N(0.5)], &[S("s")]];
    let near = "function g() { var c = 1; function f(a) { c; return a + c + c; } return f; }";
    let writes = "function g() { var c = 1; function f(a) { for (var i = 0; i < 3; i++) { bump(); c = c + a; } return c; } return f; }";
    let far = "function g() { var d = 5; function h() { var c = 1; function f(a) { bump(); return a + c + d; } return f; } return h; }";
    let hole = "function g() { let u = 1, v = 1; function f(a) { try { return a + u + v; } catch (e) { return a; } } return f; }";
    for (src, function) in [(near, 2), (writes, 2), (far, 3), (hole, 2)] {
        trained(src, function, &[&[N(1.0)]], |t| t.check(runs));
    }
}

/// The form of each phi of a loop, by the graph after the passes.
#[test]
fn the_phis_of_a_sum_have_no_box() {
    let sum =
        "function f(a) { var s = 0; for (var i = 0; i < a.length; i++) s = s + a[i]; return s; }";
    for (train, form) in [
        (L(&[1.0, 2.0]), Repr::Int32),
        (L(&[1.5, 2.5]), Repr::Float64),
    ] {
        with_graph(sum, &[&[train]], |_, g| {
            let forms: Vec<Repr> = g
                .order()
                .filter(|&n| g.node(n).op == Op::Phi)
                .map(|n| g.node(n).repr)
                .collect();
            assert_eq!(forms, [form, Repr::Int32], "{g}");
            assert_eq!(steps(g), 0, "{g}");
            let checks = |op: &Op| matches!(op, Op::CheckArray { .. } | Op::ArrayLength);
            assert_eq!(in_loops(g, checks), 0, "{g}");
        });
    }
}
