//! Functions that call `Math`, small functions, getters and setters, for the requests with live ids.

use super::check::{A, A::*};
use ep9_facts::ElementsKind;

/// Source, the arguments of the training, other arguments, and how many calls and generic steps are left in
/// the graph. A load of a global that the training did not run is a step.
pub type Row = (
    &'static str,
    &'static [&'static [A]],
    &'static [&'static [A]],
    usize,
);

const SIX: A = O(&[
    ("a", N(1.0)),
    ("b", N(2.0)),
    ("c", N(3.0)),
    ("d", N(4.0)),
    ("e", N(5.0)),
    ("h", N(6.0)),
]);
const POINT: A = P(&[("x", N(3.0)), ("y", N(4.0))]);
const HALF: A = P(&[("x", N(0.5)), ("y", N(-0.0))]);
const TEXT: A = P(&[("x", S("s")), ("y", Null)]);
const TURNED: A = P(&[("y", N(2.0)), ("x", N(1.0))]);
const BARE: A = O(&[("x", N(1.0)), ("y", N(2.0))]);
/// The accessor `v` is a property of the object itself.
const OWN_V: A = P(&[("x", N(7.0)), ("v", Acc("v"))]);

/// Arguments that are no number, or a number of another form.
const ANY1: &[&[A]] = &[
    &[N(0.0)],
    &[N(-0.0)],
    &[N(-5.0)],
    &[N(2_147_483_647.0)],
    &[N(-2_147_483_648.0)],
    &[N(2_147_483_648.0)],
    &[N(0.5)],
    &[N(-0.5)],
    &[N(1.5)],
    &[N(-2.5)],
    &[N(0.499_999_999_999_999_94)],
    &[N(4_503_599_627_370_495.5)],
    &[N(-4_503_599_627_370_497.0)],
    &[N(1e300)],
    &[N(-1e300)],
    &[N(5e-324)],
    &[N(f64::INFINITY)],
    &[N(f64::NEG_INFINITY)],
    &[N(f64::NAN)],
    &[S("2.5")],
    &[U],
    &[Null],
    &[B(true)],
    &[POINT],
];
const ANY2: &[&[A]] = &[
    &[N(1.0), N(2.0)],
    &[N(0.0), N(-0.0)],
    &[N(-0.0), N(0.0)],
    &[N(f64::NAN), N(1.0)],
    &[N(1.0), N(f64::NAN)],
    &[N(-2_147_483_648.0), N(-1.0)],
    &[N(4_294_967_295.0), N(5.0)],
    &[N(1.5), N(f64::INFINITY)],
    &[S("3"), N(1.0)],
    &[N(1.0), U],
    &[POINT, Null],
];
const INT1: &[&[A]] = &[&[N(9.0)]];
const DOUBLE1: &[&[A]] = &[&[N(2.25)]];
const INT2: &[&[A]] = &[&[N(9.0), N(-4.0)]];
const DOUBLE2: &[&[A]] = &[&[N(2.25), N(-0.5)]];
const NOW: &[&[A]] = &[&[F("floor"), N(2.25)], &[F("floor"), N(-0.5)]];
const LATER: &[&[A]] = &[
    &[F("ceil"), N(2.25)],
    &[F("id"), N(2.25)],
    &[F("floor"), S("1.5")],
    &[U, N(2.25)],
    &[N(1.0), N(2.25)],
    &[POINT, N(1.5)],
];
const POINTS: &[&[A]] = &[&[POINT, N(2.0)]];
/// Objects with 5 shapes.
const FIVE: &[&[A]] = &[
    &[O(&[("x", N(1.0))]), N(2.0)],
    &[O(&[("a", N(1.0)), ("x", N(1.0))]), N(2.0)],
    &[O(&[("b", N(1.0)), ("x", N(1.0))]), N(2.0)],
    &[O(&[("c", N(1.0)), ("x", N(1.0))]), N(2.0)],
    &[O(&[("d", N(1.0)), ("x", N(1.0))]), N(2.0)],
];
const OTHERS: &[&[A]] = &[
    &[HALF, N(2.5)],
    &[TEXT, N(2.0)],
    &[TURNED, N(2.0)],
    &[BARE, N(2.0)],
    &[OWN_V, N(2.0)],
    &[POINT, S("t")],
    &[POINT, U],
    &[POINT, N(2_147_483_647.0)],
    &[U, N(1.0)],
    &[N(1.0), N(1.0)],
    &[S("text"), N(1.0)],
    &[L(&[1.0]), N(1.0)],
];

/// The functions of `Math`.
pub const MATH: &[Row] = &[
    ("function f(x) { return Math.abs(x); }", INT1, ANY1, 0),
    ("function f(x) { return Math.abs(x); }", DOUBLE1, ANY1, 0),
    ("function f(x) { return Math.abs(x | 0); }", INT1, ANY1, 0),
    ("function f(x) { return Math.ceil(x); }", DOUBLE1, ANY1, 0),
    ("function f(x) { return Math.floor(x); }", DOUBLE1, ANY1, 0),
    ("function f(x) { return Math.floor(x | 0); }", INT1, ANY1, 0),
    ("function f(x) { return Math.trunc(x); }", DOUBLE1, ANY1, 0),
    ("function f(x) { return Math.round(x); }", DOUBLE1, ANY1, 0),
    ("function f(x) { return Math.sign(x); }", DOUBLE1, ANY1, 0),
    ("function f(x) { return Math.sign(x | 0); }", INT1, ANY1, 0),
    ("function f(x) { return Math.sqrt(x); }", DOUBLE1, ANY1, 0),
    ("function f(x) { return Math.sqrt(x | 0); }", INT1, ANY1, 0),
    ("function f(x) { return Math.fround(x); }", DOUBLE1, ANY1, 0),
    ("function f(x) { return Math.clz32(x); }", INT1, ANY1, 0),
    (
        "function f(x) { return Math.clz32(x + 0.5); }",
        DOUBLE1,
        ANY1,
        0,
    ),
    (
        "function f(x, y) { return Math.imul(x, y); }",
        INT2,
        ANY2,
        0,
    ),
    (
        "function f(x) { return Math.sin(x) + Math.cos(x); }",
        DOUBLE1,
        ANY1,
        0,
    ),
    (
        "function f(x) { return Math.exp(x | 0) + Math.log(x); }",
        INT1,
        ANY1,
        0,
    ),
    (
        "function f(x, y) { return Math.pow(x, y); }",
        DOUBLE2,
        ANY2,
        0,
    ),
    (
        "function f(x, y) { return Math.atan2(x, y) + x; }",
        INT2,
        ANY2,
        0,
    ),
    (
        "function f(x, y) { return x ** y - Math.hypot(x, y); }",
        DOUBLE2,
        ANY2,
        0,
    ),
    (
        "function f(x, y) { return (x % y) * (y % x); }",
        DOUBLE2,
        ANY2,
        0,
    ),
    (
        "function f(x, y) { return x ** 2 + Math.pow(y, 2) + 2 ** x; }",
        DOUBLE2,
        ANY2,
        0,
    ),
    ("function f(x, y) { return Math.max(x, y); }", INT2, ANY2, 0),
    (
        "function f(x, y) { return Math.max(x, y); }",
        DOUBLE2,
        ANY2,
        0,
    ),
    (
        "function f(x, y) { return Math.min(x, y); }",
        DOUBLE2,
        ANY2,
        0,
    ),
    (
        "function f(x, y) { return Math.min(x | 0, y | 0) * Math.max(x | 0, y | 0); }",
        INT2,
        ANY2,
        0,
    ),
    // The result as an int32, as an index, and in a loop.
    (
        "function f(x) { return Math.floor(x / 2) | 0; }",
        INT1,
        ANY1,
        0,
    ),
    (
        "function f(x) { return Math.floor(x / 2) + 1; }",
        INT1,
        ANY1,
        0,
    ),
    (
        "function f(x) { var s = 0; for (var i = 0; i < 4; i++) s += Math.sqrt(x + i); return s; }",
        DOUBLE1,
        ANY1,
        0,
    ),
    (
        "function f(p, x) { return p[Math.floor(x)]; }",
        &[&[L(&[1.0, 2.0, 3.0]), N(1.5)]],
        &[
            &[L(&[1.0, 2.0, 3.0]), N(-0.5)],
            &[L(&[1.0, 2.0, 3.0]), N(3.5)],
            &[L(&[1.0, 2.0, 3.0]), N(f64::NAN)],
            &[L(&[1.0, 2.0, 3.0]), S("1")],
        ],
        0,
    ),
    // More arguments than the function reads are operands too.
    (
        "function f(x, y) { return Math.floor(x, y); }",
        DOUBLE2,
        ANY2,
        0,
    ),
    // Too few arguments, more than two numbers, and an argument that is no number for certain.
    ("function f(x) { return Math.max(x); }", DOUBLE1, ANY1, 1),
    ("function f(x) { return Math.sqrt(); }", DOUBLE1, ANY1, 1),
    (
        "function f(x, y) { return Math.max(x, y, 1); }",
        DOUBLE2,
        ANY2,
        1,
    ),
    ("function f(x) { return Math.sqrt('4'); }", DOUBLE1, ANY1, 1),
    // `parseInt` of an int32 for certain, and what is none: a double, a string, no argument, another base.
    (
        "function f(x) { return parseInt(x | 0, 10) + 1; }",
        INT1,
        ANY1,
        0,
    ),
    (
        "function f(x) { return parseInt(x | 0, undefined) / 2; }",
        INT1,
        ANY1,
        0,
    ),
    // Nothing says what the argument was: an int32 at each run is left to the call too.
    ("function f(x) { return parseInt(x); }", INT1, ANY1, 1),
    (
        "function f(x, y) { return parseInt(x) * 60 + parseInt(y, 10); }",
        &[&[S("12"), S("7")]],
        ANY2,
        2,
    ),
    // A field that had int32 values only says it, also one of two shapes; a double, a string and one field of
    // two do not.
    (
        "function f(o, p) { return parseInt(o.x) + parseInt(p.x, 10); }",
        &[&[POINT, TURNED], &[TURNED, POINT]],
        &[
            &[HALF, POINT],
            &[TEXT, TEXT],
            &[P(&[("x", N(-0.0)), ("y", N(1.0))]), TURNED],
            &[P(&[("x", S("12px")), ("y", N(1.0))]), TURNED],
            &[BARE, POINT],
            &[U, POINT],
        ],
        0,
    ),
    (
        "function f(o, p) { return parseInt(o.x) + parseInt(p.x) + parseInt(o.y | 0); }",
        &[&[HALF, P(&[("x", S("4")), ("z", N(1.0))])]],
        &[&[POINT, POINT], &[TEXT, TEXT]],
        2,
    ),
    (
        "function f(o, p) { return parseInt(o.x); }",
        &[&[TURNED, U], &[P(&[("x", S("4")), ("z", N(1.0))]), U]],
        &[&[POINT, U], &[TEXT, U]],
        1,
    ),
    // The nodes of a body that turns out to be no leaf go out, and their numbers go to other nodes. What was
    // known of its loads goes out too: the string is no int32 field.
    (
        "function f(o, p) { let k = parseInt; g(o); return k(p.s); } function g(q) { let a = q.a, b = q.b, c = q.c, d = q.d, e = q.e, h = q.h; return id(a + b + c + d + e + h); }",
        &[&[SIX, O(&[("s", S("12"))])]],
        &[&[N(1.0), O(&[("s", N(12.0))])], &[SIX, N(0.0)]],
        2,
    ),
    ("function f(x) { return parseInt(x, 16); }", INT1, ANY1, 1),
    (
        "function f(x) { return parseInt(x / 2); }",
        &[&[N(8.0)]],
        ANY1,
        0,
    ),
    (
        "function f(x) { return parseInt(x / 2); }",
        DOUBLE1,
        ANY1,
        1,
    ),
    ("function f(x) { return parseInt(); }", INT1, ANY1, 1),
    ("function f(x) { return parseInt('7'); }", INT1, ANY1, 1),
    ("function f(x, y) { return parseInt(x, y); }", INT2, ANY2, 1),
    // Another function in the place of this one: in the arguments, before the call, between two calls.
    ("function f(g, x) { return g(x); }", NOW, LATER, 0),
    (
        "function f(g, x) { var a = Math.floor(x); Math.floor = g; return a + Math.floor(x); }",
        NOW,
        LATER,
        0,
    ),
    (
        "function f(x) { var s = 0; for (var i = 0; i < 3; i++) { s += Math.floor(x + i); if (i == 1 && x < 0) retune(); } return s; }",
        DOUBLE1,
        &[&[N(-2.25)], &[N(-1.0)]],
        2,
    ),
    (
        "function f(x, y) { if (x < 0) retune(); return Math.max(x, y); }",
        DOUBLE2,
        &[&[N(-2.25), N(1.0)]],
        2,
    ),
    // Two callees at one site.
    (
        "function f(g, x) { return g(x); }",
        &[&[F("floor"), N(2.25)], &[F("ceil"), N(2.25)]],
        LATER,
        1,
    ),
    // The site saw `id`.
    (
        "function f(g, x) { return g(x); }",
        &[&[F("id"), N(2.25)]],
        NOW,
        1,
    ),
];

/// The calls of small functions.
pub const LEAVES: &[Row] = &[
    (
        "function f(o, i) { return g(o, i); } function g(p, q) { return p.x + q; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return g(i, i) + g(1, i); } function g(p, q) { return p * q - 1; }",
        POINTS,
        OTHERS,
        0,
    ),
    // Branches, one return and more.
    (
        "function f(o, i) { return g(i, 3) + 1; } function g(a, b) { return a < b ? a : b; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { if (a < 0) return -a; if (a > 5) return a / 2; return a; }",
        &[&[POINT, N(2.0)], &[POINT, N(-2.0)], &[POINT, N(9.0)]],
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return g(i) + 1; } function g(a) { var r; if (a < 5) { r = a + 1; } else { r = a - 1; } return r * 2; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return g(o) ? 1 : 2; } function g(o) { return o !== null && o !== undefined && o.x > 2; }",
        POINTS,
        OTHERS,
        0,
    ),
    // In a loop, with a branch.
    (
        "function f(o, i) { var s = 0; for (var k = 0; k < 4; k++) s = g(s, o.x); return s; } function g(a, b) { return a > 5 ? a - b : a + b; }",
        POINTS,
        OTHERS,
        0,
    ),
    // A getter that gives a method, which does not read `this`; `o.k` of the world is 5.
    (
        "function f(o, i) { return o.v2(i) + o.k; } function get_v2() { return h; } function h(a) { return a + 1; }",
        POINTS,
        OTHERS,
        0,
    ),
    // Stores: checks before the first one, a value that is no cell.
    (
        "function f(o, i) { g(o, i); return o.x; } function g(p, q) { p.x = q + 1; p.y = 3; }",
        POINTS,
        OTHERS,
        0,
    ),
    // A check after a store: the store waits. And a store that can need the barrier.
    (
        "function f(o, i) { g(o, i); return o.x; } function g(p, q) { p.x = 1; p.y = q + 1; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { g(o, o); return 1; } function g(p, q) { p.x = q; }",
        &[&[HALF, N(1.0)]],
        OTHERS,
        1,
    ),
    // `Math` in a leaf.
    (
        "function f(o, i) { return g(i, o.x); } function g(a, b) { return Math.sqrt(a * a + b * b); }",
        POINTS,
        OTHERS,
        0,
    ),
    // Fewer arguments and more.
    (
        "function f(o, i) { return g(i); } function g(a, b) { return b === undefined ? a : 7; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return g(i, 2, o); } function g(a) { return a + 1; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return g(); } function g() { return 7; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return g(i); } function g() { }",
        POINTS,
        OTHERS,
        0,
    ),
    // The operands of the caller stay as they are when a leaf writes its parameters.
    (
        "function f(o, i) { var r = g(i, o.x); return r + i + o.x; } function g(a, b) { a = a + b; b = a * 2; return b; }",
        POINTS,
        OTHERS,
        0,
    ),
    // A path that ends with an error leaves.
    (
        "function f(o, i) { return g(i); } function g(a) { if (a > 1) return a; throw a; }",
        POINTS,
        OTHERS,
        0,
    ),
    // Not in the graph: a load and a store that saw too many shapes.
    (
        "function f(o, i) { return g(o, i); } function g(p, q) { if (q < 5) return p.x + q; return q; }",
        FIVE,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { g(o, i); return i; } function g(p, q) { if (q < 5) p.x = q; }",
        FIVE,
        OTHERS,
        1,
    ),
    // Not in the graph: a global that is not there, and a property of a number. T0 runs both each time and
    // records nothing (rule T11).
    (
        "function f(o, i) { return g(o, i) + g(o, i + 1); } function g(p, q) { if (q < 1) return 5; if (typeof missing === 'undefined') return p.x; return p.y; }",
        POINTS,
        OTHERS,
        2,
    ),
    (
        "function f(o, i) { return (g(i) ? 1 : 2) + (g(i + 1) ? 3 : 4); } function g(q) { if (q < 1) return 5; return q.size; }",
        POINTS,
        OTHERS,
        2,
    ),
    // Not in the graph: a sloppy function that reads `this` with no receiver, the arguments object,
    // `new.target`, a call, a loop, a handler, a string constant, more than 48 instructions, a class
    // constructor, the function itself.
    (
        "function f(o, i) { return g(i); } function g(a) { return this === o ? 1 : a; } function o() { }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { return arguments.length + a; }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { return new.target === undefined ? a : 1; }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { return id(a) + 1; }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { while (a > 1) a = a / 4; return a; }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { try { return a + 1; } catch (e) { return 0; } }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { return a > 1 ? 'big' : 0; }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { return a + a * a + a * a * a + a - a * 2 + a * 3 - a * 4 + a * 5 - a * 6 + a * 7 - a * 8 + a * 9 - a * 10 + a * 11; }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { try { return C(i); } catch (e) { return 1; } } class C { constructor(x) { } }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { return i < 1 ? 1 : i * f(o, i - 1); }",
        &[&[POINT, N(5.0)]],
        OTHERS,
        1,
    ),
    // Leaves in a leaf (rule T8): one, two after each other, three in each other, and one more; two that call
    // each other; one that is no leaf.
    (
        "function f(o, i) { return g(i); } function g(a) { return h(a) + 1; } function h(a) { return a * 2; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return g(i) + g(o.x); } function g(a) { return h(a, 1) + h(a, 2); } function h(a, b) { return a < b ? a : a * b; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { return h(a) + 1; } function h(a) { return k(a) * 2; } function k(a) { return a - 3; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { return h(a) + 1; } function h(a) { return k(a) * 2; } function k(a) { return l(a) - 3; } function l(a) { return a + a; }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { return a < 1 ? 0 : h(a - 1); } function h(a) { return a < 1 ? 1 : g(a - 1); }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { return h(a) + h(1); } function h(a) { return id(a) * 2; }",
        POINTS,
        OTHERS,
        1,
    ),
    // The context of a leaf is that of its function: the variable `c` is 10, and `d` has no value yet.
    (
        "function f(o, i) { return in_g(i) + 1; } function m() { var c = 1; let d = 2; function in_g(a) { return a + c; } }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return in_g(i); } function m() { var c = 1; let d = 2; function in_g(a) { return a < 9 ? c : d; } }",
        POINTS,
        &[&[POINT, N(12.0)], &[POINT, S("s")]],
        0,
    ),
    // A test of any value, and the same two objects or booleans.
    (
        "function f(o, i) { return g(o.x) + g(o.y) + g(o) + g(i) + g(o.z); } function g(a) { if (a) return 1; return !a ? 2 : 3; }",
        POINTS,
        &[
            &[HALF, N(0.0)],
            &[HALF, N(-0.0)],
            &[HALF, N(f64::NAN)],
            &[TEXT, S("")],
            &[TEXT, S("s")],
            &[TEXT, B(true)],
            &[TEXT, B(false)],
            &[TEXT, L(&[])],
            &[TEXT, F("id")],
            &[TEXT, U],
            &[P(&[("x", Symbol), ("y", Big(0))]), Big(0)],
            &[P(&[("x", Big(0)), ("y", Big(1))]), Symbol],
            &[P(&[("x", Big(1 << 31 | 2)), ("y", N(1.0))]), Big(3)],
        ],
        0,
    ),
    // The same with no body: the value of each run is a BigInt or a symbol.
    (
        "function f(a, b) { var s = 0; for (var i = 1; i < 4; i++) { if (a) s = s + i; if (!b) s = s + i * 10; } return s; }",
        &[&[Big(1), Symbol], &[Big(0), Symbol]],
        &[
            &[Symbol, Big(0)],
            &[Big(0), Big(1 << 31 | 1)],
            &[S(""), N(0.0)],
            &[S("s"), N(0.5)],
            &[POINT, Null],
            &[B(true), B(false)],
            &[N(f64::NAN), U],
            &[N(5.0), N(-0.0)],
        ],
        0,
    ),
    (
        "function f(o, i) { return (g(o, i) ? 1 : 0) + (g(o, o) ? 2 : 0); } function g(a, b) { return a == b; }",
        &[&[POINT, POINT]],
        &[
            &[POINT, Same(0)],
            &[POINT, N(1.0)],
            &[S("s"), S("s")],
            &[F("id"), F("id")],
            &[Null, U],
            &[L(&[1.0]), L(&[1.0])],
        ],
        0,
    ),
    (
        "function f(o, i) { return g(o.x < 9, i < 9) ? 1 : g(i, i) ? 2 : 3; } function g(a, b) { return a === b; }",
        &[&[POINT, B(true)], &[POINT, B(false)]],
        OTHERS,
        2,
    ),
    // Another function in the place of this one.
    (
        "function f(o, i) { var a = g(i); g = h; return a * 10 + g(i); } function g(a) { return a + 1; } function h(a) { return a - 1; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(c, i) { return c(i) * 2; } function g(a) { return a + 1; } function h(a) { return a - 1; } class C { }",
        &[&[F("g"), N(3.0)]],
        &[
            &[F("g"), S("s")],
            &[F("h"), N(3.0)],
            &[F("C"), N(3.0)],
            &[F("floor"), N(3.0)],
            &[F("id"), N(3.0)],
            &[U, N(3.0)],
            &[N(1.0), N(3.0)],
        ],
        0,
    ),
];

const WITH_NEXT: A = P(&[("x", N(1.0)), ("next", POINT)]);
const WITH_NULL: A = P(&[("x", N(1.0)), ("next", Null)]);
/// An object with the other prototype.
const FAR: A = Q(&[("x", N(6.0)), ("y", N(0.5))]);
/// The calls of one site have objects of both prototypes.
// Other fields than those of the two: a fact of this world does not name the prototype of an object.
const TOP: A = R(&[("x", N(6.0)), ("y", N(8.0)), ("w", N(0.0))]);
const THREE: &[&[A]] = &[
    &[POINT, N(2.0)],
    &[FAR, N(2.0)],
    &[TOP, N(2.0)],
    &[POINT, N(5.0)],
    &[TOP, N(5.0)],
];
const BOTH: &[&[A]] = &[&[POINT, N(2.0)], &[FAR, N(2.0)]];
/// Receivers of every kind, with a second argument that is a number and one that is none.
const RECEIVERS: &[&[A]] = &[
    &[POINT, N(2.0)],
    &[HALF, N(2.5)],
    &[TEXT, N(2.0)],
    &[TURNED, N(2.0)],
    &[FAR, N(2.0)],
    &[FAR, S("t")],
    &[BARE, N(2.0)],
    &[P(&[]), N(1.0)],
    &[P(&[("x", N(1.0)), ("size", F("id"))]), N(2.0)],
    &[P(&[("x", N(1.0)), ("size", N(2.0))]), N(2.0)],
    &[POINT, U],
    &[POINT, N(2_147_483_647.0)],
    &[U, N(1.0)],
    &[Null, N(1.0)],
    &[N(1.0), N(1.0)],
    &[N(0.5), N(1.0)],
    &[S("text"), N(1.0)],
    &[B(true), N(1.0)],
    &[L(&[1.0]), N(1.0)],
    &[F("id"), N(1.0)],
    &[Proto, N(1.0)],
];

const WORDS: &[&[A]] = &[&[S("abc"), N(3.0)], &[S(""), N(2.0)]];
const LETTERS: &[&[A]] = &[
    &[S("a"), N(1.0)],
    &[S("some more words"), N(2.0)],
    &[S("caf\u{e9}"), N(3.0)],
    &[S("2 \u{20ac} or \u{1f600}"), N(4.0)],
    &[S(""), N(5.0)],
    &[S("yet another one"), N(6.0)],
];
const WORDS_OR: &[&[A]] = &[
    &[S("t"), N(2.5)],
    &[S("four"), N(4.0)],
    &[N(2.0), N(2.0)],
    &[POINT, N(2.0)],
    &[L(&[1.0]), N(2.0)],
    &[B(true), S("s")],
    &[S("a longer text"), Null],
];

/// Loads from a string: its length, and the properties of its prototype.
pub const TEXTS: &[Row] = &[
    (
        "function f(s, n) { var t = 0; for (var i = 0; i < n; i++) t = t + s.length; return t; }",
        WORDS,
        WORDS_OR,
        0,
    ),
    (
        "function f(s, n) { var t = 0; for (var i = 0; i < n; i++) t = t + s.k * s.length; return t; }",
        WORDS,
        WORDS_OR,
        0,
    ),
    // The value changes, and then the shape.
    (
        "function f(s, n) { var t = s.k; poke(); t = t + s.k; if (n > 3) extend(); return t + s.k; }",
        WORDS,
        WORDS_OR,
        3,
    ),
    (
        "function f(s, n) { return s.size(n); } function any_size(k) { 'use strict'; return this.length + k; }",
        WORDS,
        WORDS_OR,
        0,
    ),
    // A property that one of its prototypes further up has, and one that none has: a step.
    (
        "function f(s, n) { return s.size(n); } function far_size(k) { 'use strict'; return this.length * k; }",
        WORDS,
        WORDS_OR,
        0,
    ),
    ("function f(s, n) { return s.none; }", WORDS, WORDS_OR, 1),
    // Each string, in each form of its cell.
    (
        "function f(s, n) { var h = n; for (var i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0; return h; }",
        LETTERS,
        WORDS_OR,
        0,
    ),
    (
        "function f(s, n) { return s.charCodeAt() + s.charCodeAt(n) + n; }",
        &[&[S("abcd"), N(3.0)], &[S("zyxwvu"), N(1.0)]],
        &[
            &[S("abcd"), N(4.0)],
            &[S("abcd"), N(-1.0)],
            &[S("abcd"), N(1.5)],
            &[S("abcd"), S("2")],
            &[S("a\u{e9}\u{20ac}\u{1f600}"), N(4.0)],
            &[POINT, N(0.0)],
            &[N(12.0), N(1.0)],
        ],
        0,
    ),
];

/// Methods that read `this`: `any_<name>` is one of the first prototype, and `far_<name>` one of the second.
pub const METHODS: &[Row] = &[
    // Three prototypes: the middle one of the bodies is below one branch and above another. Bodies that load,
    // and bodies whose stores wait.
    (
        "function f(o, i) { return o.x * 2 + o.add(i); } function any_add(k) { return this.x + k; } function far_add(k) { return this.y - k; } function top_add(k) { return k > 3 ? this.x : k; }",
        THREE,
        RECEIVERS,
        0,
    ),
    (
        "function f(o, i) { o.put(i); return o.x + o.y; } function any_put(k) { this.x = k; if (k > 3) this.y = 1; } function far_put(k) { this.y = k; this.x = this.x + 1; } function top_put(k) { this.y = this.x; if (k > 3) this.x = k; else this.y = k; }",
        THREE,
        RECEIVERS,
        0,
    ),
    // The receiver has a check of its shape. A sloppy function, and a strict one.
    (
        "function f(o, i) { return o.size(i); } function any_size(k) { return this.x * k + this.y; }",
        POINTS,
        RECEIVERS,
        0,
    ),
    (
        "function f(o, i) { return o.size(i); } function any_size(k) { 'use strict'; return this.x * k + this.y; }",
        POINTS,
        RECEIVERS,
        0,
    ),
    // The receiver itself: a sloppy function gets an object for a number, and a strict one the number.
    (
        "function f(o, i) { return o.me(i) === o ? 1 : 2; } function any_me(k) { return this; }",
        POINTS,
        RECEIVERS,
        0,
    ),
    (
        "function f(o, i) { return o.me(i) === o ? 1 : 2; } function any_me(k) { 'use strict'; return this; }",
        POINTS,
        RECEIVERS,
        0,
    ),
    // No check of the receiver is above the call: the name of the method comes from a parameter, which is a
    // generic load.
    (
        "function f(o, i, k) { return o[k](i); } function any_size(k) { return this.x + k; }",
        &[&[POINT, N(2.0), S("size")]],
        &[
            &[TURNED, N(2.0), S("size")],
            &[N(1.0), N(2.0), S("size")],
            &[S("text"), N(2.0), S("size")],
            &[B(false), N(2.0), S("size")],
            &[L(&[1.0]), N(2.0), S("size")],
            &[F("id"), N(2.0), S("size")],
            &[BARE, N(2.0), S("size")],
        ],
        1,
    ),
    (
        "function f(o, i, k) { return o[k](i) === o; } function any_me(k) { 'use strict'; return this; }",
        &[&[N(5.0), N(2.0), S("me")]],
        &[
            &[N(0.5), N(2.0), S("me")],
            &[S("text"), N(2.0), S("me")],
            &[POINT, N(2.0), S("me")],
        ],
        1,
    ),
    // No receiver at all: that of a sloppy function is the global object.
    (
        "function f(o, i) { return g(i); } function g(a) { 'use strict'; return this === undefined ? a : 1; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return g(i); } function g(a) { return this.gx + a; }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { return (0, o.size)(i); } function any_size(a) { return a + this.gx; }",
        POINTS,
        OTHERS,
        1,
    ),
    // A method that writes, one that calls a method of the same object, and one that calls one of another.
    (
        "function f(o, i) { o.add(i); o.add(1); return o.x; } function any_add(k) { this.x = this.x + k; this.y = this.y - k; }",
        POINTS,
        RECEIVERS,
        0,
    ),
    (
        "function f(o, i) { return o.both(i); } function any_both(k) { return this.size(k) + this.size(1); } function any_size(k) { return this.x * k + this.y; }",
        POINTS,
        RECEIVERS,
        0,
    ),
    (
        "function f(o, i) { return o.deep(i); } function any_deep(k) { return this.next.size(k) + this.x; } function any_size(k) { return this.x * k; }",
        &[&[WITH_NEXT, N(2.0)]],
        &[
            &[WITH_NEXT, S("s")],
            &[WITH_NULL, N(2.0)],
            &[POINT, N(2.0)],
            &[FAR, N(2.0)],
        ],
        0,
    ),
    // The operands of a call in a body do not live after it, and its result does.
    (
        "function f(o, i) { var s = 0; for (var k = 0; k < 4; k++) { s = s + o.pick(k, i); } return s; } function any_pick(a, b) { return this.less(a, b) ? this.x : this.y; } function any_less(a, b) { return a < b; }",
        POINTS,
        RECEIVERS,
        0,
    ),
    // The stores of a body wait for its later checks: a load that can see one, the same object by two names,
    // two paths that meet, a path that returns early.
    (
        "function f(o, i, q) { return o.put(i, q) + q.x + o.y; } function any_put(k, q) { this.x = k; this.y = 7; return q.x; }",
        &[&[POINT, N(2.0), HALF]],
        &[
            &[POINT, N(2.0), Same(0)],
            &[POINT, N(2.0), POINT],
            &[POINT, N(2.0), TEXT],
            &[POINT, N(2.0), U],
            &[POINT, S("s"), Same(0)],
        ],
        0,
    ),
    // A check of what such a load gives is below the store.
    (
        "function f(o, i, q) { return o.put(i, q) + q.x + o.y; } function any_put(k, q) { this.x = k; this.y = 7; return q.x + k; }",
        &[&[POINT, N(2.0), HALF]],
        &[
            &[POINT, N(2.0), Same(0)],
            &[POINT, N(2.0), POINT],
            &[POINT, N(2.0), TEXT],
            &[POINT, N(2.0), U],
            &[POINT, S("s"), Same(0)],
        ],
        1,
    ),
    (
        "function f(o, i) { return o.put(i) + o.x * 10 + o.y; } function any_put(k) { this.x = 1; if (k > 3) { this.y = 2; } else { this.x = k; } return this.x; }",
        &[&[POINT, N(2.0)], &[POINT, N(5.0)]],
        RECEIVERS,
        0,
    ),
    (
        "function f(o, i) { return o.put(i) + o.x * 10 + o.y; } function any_put(k) { this.x = 1; if (k > 3) return 5; this.y = k * 2; return k; }",
        &[&[POINT, N(2.0)], &[POINT, N(5.0)]],
        RECEIVERS,
        0,
    ),
    (
        "function f(o, i) { return o.put(i) + o.x; } function any_put(k) { this.x = 1; this.y = 2; this.x = 3; this.set(k); this.y = k; return this.x; } function any_set(k) { this.x = k - 1; }",
        POINTS,
        RECEIVERS,
        0,
    ),
    // A path that T0 never ran is no leaf (rule T11), and an error is one: with a store that waits above
    // them.
    (
        "function f(o, i) { return o.put(i) + o.x; } function any_put(k) { this.x = 1; if (k > 8) return this.next.x; this.y = k; return k; }",
        POINTS,
        &[
            &[POINT, N(9.0)],
            &[WITH_NEXT, N(9.0)],
            &[WITH_NULL, N(9.0)],
            &[HALF, N(9.0)],
        ],
        1,
    ),
    (
        "function f(o, i) { try { return o.put(i) + o.x; } catch (e) { return o.x + e; } } function any_put(k) { this.x = 1; if (k > 8) throw k; this.y = k; return k; }",
        POINTS,
        &[&[POINT, N(9.0)], &[HALF, N(9.0)], &[FAR, N(1.0)]],
        0,
    ),
    // An error on the last path, with a store that waits: it is no store of the paths that return.
    (
        "function f(o, i) { o.put(i); return o.x; } function any_put(k) { if (k > 100) return 1; if (k < 50) return 2; this.x = 5; throw 1; }",
        &[&[POINT, N(120.0)], &[POINT, N(3.0)], &[POINT, N(70.0)]],
        RECEIVERS,
        0,
    ),
    // Two stores to one object by two names, where the second one has two shapes.
    (
        "function f(o, q) { o.put(q); return o.x * 10 + q.x; } function any_put(q) { this.x = 1; q.x = 2; }",
        &[&[POINT, TURNED], &[POINT, POINT], &[POINT, Same(0)]],
        &[
            &[TURNED, POINT],
            &[TURNED, Same(0)],
            &[POINT, TEXT],
            &[POINT, U],
        ],
        1,
    ),
    // A store that waits above the call of one of two methods.
    (
        "function f(o, q, i) { return g(q, o, i) + o.x; } function g(u, o, i) { o.x = 9; return u.size(i); } function any_size(k) { return k * 2; } function far_size(k) { return k - 7; }",
        &[&[POINT, FAR, N(1.0)], &[POINT, POINT, N(1.0)]],
        &[
            &[POINT, Same(0), N(3.0)],
            &[FAR, POINT, N(3.0)],
            &[POINT, FAR, S("s")],
            &[POINT, U, N(1.0)],
        ],
        0,
    ),
    // Every path ends with an error.
    (
        "function f(o, i) { try { o.put(i); } catch (e) { return e; } } function any_put(k) { throw this.x + k; }",
        POINTS,
        RECEIVERS,
        1,
    ),
    // Objects with two prototypes at one site: two functions, the same one, one that is no leaf.
    (
        "function f(o, i) { return o.size(i) + 1; } function any_size(k) { return this.x * k; } function far_size(k) { return this.y - k; }",
        BOTH,
        RECEIVERS,
        0,
    ),
    (
        "function f(o, i) { o.put(i); return o.x + o.y; } function any_put(k) { this.x = k; if (k > 3) this.y = 1; } function far_put(k) { this.y = k; this.x = this.x + 1; }",
        &[&[POINT, N(2.0)], &[FAR, N(2.0)], &[POINT, N(5.0)]],
        RECEIVERS,
        0,
    ),
    // Two methods of each prototype, and the first one is no leaf.
    (
        "function f(o, i) { return o.first(i) + o.size(i); } function any_first(k) { return id(k); } function any_size(k) { return this.x * k; } function far_first(k) { return id(k); } function far_size(k) { return this.y - k; }",
        BOTH,
        RECEIVERS,
        1,
    ),
    (
        "function f(o, i) { return o.far(i) + 1; } function far_size(k) { return 1; }",
        BOTH,
        RECEIVERS,
        1,
    ),
    (
        "function f(o, i) { return o.size(i) + 1; } function any_size(k) { return this.x * k; } function far_size(k) { return id(this.y - k); }",
        BOTH,
        RECEIVERS,
        1,
    ),
    (
        "function f(o, i) { var s = 0; for (var k = 0; k < 4; k++) { s = s + o.size(k); if (k == i) relink(); } return s; } function any_size(k) { return this.x * k; } function any_other(k) { return this.x - k; } function far_size(k) { return this.y - k; }",
        &[&[POINT, N(9.0)], &[FAR, N(9.0)]],
        &[&[POINT, N(1.0)], &[POINT, N(2.0)], &[FAR, N(1.0)]],
        2,
    ),
    // One site, where one of the objects has the method itself.
    (
        "function f(o, i) { return o.size(i); } function any_size(k) { return this.x * k; } function h(k) { return k; }",
        &[
            &[POINT, N(2.0)],
            &[P(&[("x", N(1.0)), ("size", F("h"))]), N(2.0)],
        ],
        RECEIVERS,
        1,
    ),
    // The method changes: before the call, and between two of them.
    (
        "function f(o, i) { if (i < 1) relink(); return o.size(i); } function any_size(k) { return this.x * k; } function any_other(k) { return this.x - k; }",
        POINTS,
        &[&[POINT, N(0.0)], &[POINT, N(-1.5)]],
        2,
    ),
    (
        "function f(o, i, p) { var a = o.size(i); if (i > 2) p.size = h; return a * 100 + o.size(i); } function any_size(k) { return this.x * k; } function h(k) { return this.x - k; }",
        &[&[POINT, N(1.0), Proto], &[POINT, N(5.0), P(&[])]],
        &[&[POINT, N(5.0), Proto], &[HALF, N(5.0), Proto]],
        0,
    ),
];

/// Getters and setters.
pub const ACCESSORS: &[Row] = &[
    // Of a prototype, and of the object itself.
    (
        "function f(o, i) { return o.v + i; } function get_v() { return this.x; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return o.v + i; } function get_v() { return this.x * 2; }",
        &[&[OWN_V, N(2.0)]],
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return o.len; } function get_len() { return this.x < 0 ? 0 : Math.sqrt(this.x * this.x + this.y * this.y); }",
        POINTS,
        OTHERS,
        0,
    ),
    // A setter: the value of the expression, and the accumulator after it.
    (
        "function f(o, i) { o.v = i; return o.x; } function set_v(a) { this.x = a; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { return (o.v = i) + o.x; } function set_v(a) { this.x = a * 2; }",
        POINTS,
        OTHERS,
        0,
    ),
    (
        "function f(o, i) { o.v = o.v + i; return o.x; } function get_v() { return this.x; } function set_v(a) { this.x = a; }",
        POINTS,
        OTHERS,
        0,
    ),
    // Only one of the two.
    (
        "function f(o, i) { return o.v === undefined ? i : 1; } function set_v(a) { this.x = a; }",
        POINTS,
        OTHERS,
        1,
    ),
    (
        "function f(o, i) { o.v = i; return o.x; } function get_v() { return this.x; }",
        POINTS,
        OTHERS,
        1,
    ),
    // Other functions for the same property, in a loop.
    (
        "function f(o, i) { var s = 0; for (var k = 0; k < 4; k++) { s += o.v; if (k == i) redefine(); } return s; } function get_v() { return this.x; }",
        &[&[POINT, N(9.0)]],
        &[&[POINT, N(1.0)], &[POINT, N(2.0)], &[TURNED, N(0.0)]],
        2,
    ),
    // Not in the graph: a call of a function.
    (
        "function f(o, i) { return o.v; } function get_v() { return id(this.x); }",
        POINTS,
        OTHERS,
        1,
    ),
    // Two shapes.
    (
        "function f(o, i) { return o.v; } function get_v() { return this.x; }",
        &[&[POINT, N(1.0)], &[TURNED, N(1.0)]],
        OTHERS,
        1,
    ),
    // An array of objects, and a missing `this.x`.
    (
        "function f(l) { var s = 0; for (var i = 0; i < l.length; i++) s += l[i].v; return s; } function get_v() { return this.x; }",
        &[&[K(ElementsKind::PackedElements, &[POINT, POINT, POINT])]],
        &[
            &[K(ElementsKind::PackedElements, &[POINT, HALF, TEXT])],
            &[K(ElementsKind::PackedElements, &[POINT, TURNED, OWN_V])],
            &[K(ElementsKind::PackedElements, &[POINT, U])],
        ],
        0,
    ),
];

const ROW: A = O(&[("x", N(0.25)), ("y", N(-1.5)), ("z", N(3.5))]);
const OTHER_ROW: A = O(&[("x", N(1.25)), ("y", N(0.5)), ("z", N(-2.5))]);

/// Loops with calls of the kind that a program with small helper functions has: the shape of the loops of
/// some known programs, with the calls that T2 is for.
pub const LOOPS: &[(&str, &str, &[&[A]])] = &[
    // The tests of a task by its state bits (richards).
    (
        "states",
        "function f(list, n) { var runs = 0; for (var k = 0; k < n; k++) { for (var i = 0; i < list.length; i++) { var t = list[i]; if (held(t)) { t.count = t.count + 1; } else if (ready(t.state, t.count)) { runs = runs + 1; t.state = t.state ^ 1; } } } return runs; } function held(t) { return (t.state & 4) !== 0 || t.state === 2; } function ready(s, c) { return (s & 1) === 0 || c > 1000; }",
        &[&[
            K(
                ElementsKind::PackedElements,
                &[
                    O(&[("state", N(0.0)), ("count", N(1.0))]),
                    O(&[("state", N(1.0)), ("count", N(1.0))]),
                    O(&[("state", N(4.0)), ("count", N(1.0))]),
                ],
            ),
            N(4.0),
        ]],
    ),
    // The weakest strength of a list of variables (delta-blue).
    (
        "strengths",
        "function f(list, first) { var out = first; for (var i = 0; i < list.length; i++) { var s = list[i]; out = weakest(s, out); if (stronger(out, s)) out = s; if (weaker(first, out)) return i; } return out.value; } function stronger(a, b) { return a.value < b.value; } function weaker(a, b) { return a.value > b.value; } function weakest(a, b) { return weaker2(a, b) ? a : b; } function weaker2(a, b) { return a.value > b.value; }",
        &[&[
            K(
                ElementsKind::PackedElements,
                &[
                    O(&[("value", N(3.0))]),
                    O(&[("value", N(1.0))]),
                    O(&[("value", N(2.0))]),
                ],
            ),
            O(&[("value", N(0.0))]),
        ]],
    ),
    // A normal, its length, and a colour between 0 and 255 (raytrace).
    (
        "shade",
        "function f(a, b, n) { var sum = 0; for (var i = 0; i < n; i++) { var x = a.x + b.x * i, y = a.y + b.y * i, z = a.z + b.z * i; var d = Math.sqrt(x * x + y * y + z * z); var c = Math.max(0, dot(a, b) / d); sum = sum + Math.floor(Math.min(c, 1) * 255); } return sum; } function dot(p, q) { return p.x * q.x + p.y * q.y + p.z * q.z; }",
        &[&[ROW, OTHER_ROW, N(6.0)]],
    ),
    // The helpers of a physics step on two vectors (Box2D).
    (
        "contacts",
        "function f(a, b, n) { var most = 0; for (var i = 0; i < n; i++) { var s = dot(a, b), c = cross(a, b); var d = Math.sqrt(s * s + c * c); var t = clamp(s / d, -1, 1); a.x = a.x + t * 0.5; a.y = a.y - t * b.y; most = Math.max(most, Math.abs(t)); } return most; } function dot(p, q) { return p.x * q.x + p.y * q.y; } function cross(p, q) { return p.x * q.y - p.y * q.x; } function clamp(v, low, high) { return v < low ? low : v > high ? high : v; }",
        &[&[ROW, OTHER_ROW, N(6.0)]],
    ),
    // One bit operation on each digit, and the bits of a digit (crypto).
    (
        "bits",
        "function f(p, q, n) { var all = 0; for (var i = 0; i < p.length; i++) { q[i] = op(p[i], q[i]) & 268435455; all = all + count(q[i]); } return all + n; } function op(x, y) { return x ^ y; } function count(x) { return 32 - Math.clz32(x); }",
        &[&[
            L(&[268_435_455.0, 1.0, 77.0, 123_456_789.0]),
            L(&[5.0, 6.0, 7.0, 8.0]),
            N(1.0),
        ]],
    ),
    // The place of a cell of a grid, by a function (navier-stokes).
    (
        "cells",
        "function f(x, s, n, dt) { var last = 0; for (var j = 1; j < 3; j++) for (var i = 1; i < 3; i++) { var k = at(i, j, n); x[k] = x[k] + dt * s[k]; last = Math.max(last, x[k]); } return last; } function at(i, j, n) { return i + j * n; }",
        &[&[
            L(&[
                0.5, 1.5, 2.5, 3.5, 0.5, 1.5, 2.5, 3.5, 0.5, 1.5, 2.5, 3.5, 0.5, 1.5, 2.5, 3.5,
            ]),
            L(&[
                1.5, 1.5, 2.5, 3.5, 0.5, 1.5, 2.5, 3.5, 0.5, 1.5, 2.5, 3.5, 0.5, 1.5, 2.5, 3.5,
            ]),
            N(4.0),
            N(0.125),
        ]],
    ),
    // Getters and a setter in a loop.
    (
        "getters",
        "function f(o, n) { var s = 0; for (var i = 0; i < n; i++) { s = s + o.size; o.v = s & 7; } return s; } function get_size() { return this.x * this.y; } function set_v(a) { this.x = a; }",
        &[&[P(&[("x", N(3.0)), ("y", N(4.0))]), N(6.0)]],
    ),
    // Methods that read `this`.
    (
        "methods",
        "function f(o, n) { var s = 0; for (var i = 0; i < n; i++) s = s + o.scale(i); return s; } function size(k) { return this.x * k + this.y; }",
        &[&[
            P(&[("x", N(3.0)), ("y", N(4.0)), ("scale", F("size"))]),
            N(6.0),
        ]],
    ),
];

const TWO: &[&[A]] = &[&[N(3.0), N(4.5)]];
const TWO_MORE: &[&[A]] = &[
    &[N(1.0), N(2.0)],
    &[N(0.5), N(-0.0)],
    &[S("s"), N(1.0)],
    &[N(1.0), Null],
    &[POINT, U],
    &[N(f64::NAN), POINT],
];
/// Objects that only an exit needs: each program leaves with one in a register, for some arguments.
pub const SUNK: &[Row] = &[
    (
        "function f(a, b) { let p = new P(a, b); let s = p.x * 2 + 1; return s + p.y; } function P(x, y) { this.x = x; this.y = y; }",
        TWO,
        TWO_MORE,
        0,
    ),
    (
        "function f(a, b) { let p = new P(a, b); let q = p; let s = p.x * 2; return s + q.y * 3; } function P(x, y) { this.x = x; this.y = y; }",
        TWO,
        TWO_MORE,
        0,
    ),
    (
        "function f(a, b) { let p = new P(a, b); let q = new P(b, 1); let s = p.x * q.x; return s - p.y * q.y; } class P { x; y; constructor(x, y) { this.x = x; this.y = y; } }",
        TWO,
        TWO_MORE,
        0,
    ),
    (
        "function f(a, b) { let s = 0; for (let i = 0; i < 5; i++) { let p = new P(i * 0.5, a); let q = new P(p.x + b, i); s = s + q.x * p.y; } return s; } function P(x, y) { this.x = x; this.y = y; }",
        TWO,
        TWO_MORE,
        0,
    ),
    (
        "function f(a, b) { let p = new P(a, b); let s = p.sum(); return s + p.y * 2; } function P(x, y) { this.x = x; this.y = y; } function P_sum() { return this.x * this.y; }",
        TWO,
        TWO_MORE,
        0,
    ),
];
/// `new` of a small constructor. A name that starts with a capital is one; `P_sum` is a method of the objects of
/// `P`.
pub const NEWS: &[Row] = &[
    (
        "function f(a, b) { let p = new P(a, b); return p; } function P(x, y) { this.x = x; this.y = y; }",
        TWO,
        TWO_MORE,
        0,
    ),
    (
        "function f(a, b) { let p = new P(a, b); return p.x + p.y; } class P { x; y; constructor(x, y) { this.x = x; this.y = y; } }",
        TWO,
        TWO_MORE,
        0,
    ),
    (
        "function f(a, b) { let p = new P(a, b); let q = new P(b, a); p.x = q; q.y = 7; return p; } class P { x = 1; y = 2; constructor(x, y) { this.x = x; this.y = y; } }",
        TWO,
        TWO_MORE,
        0,
    ),
    (
        "function f(a, b) { let s = 0; for (let i = 0; i < 4; i++) { let p = new P(a, i); s = s + p.sum(); a = p.y; } return s; } function P(x, y) { this.x = x; this.y = y; } function P_sum() { return this.x + this.y; }",
        TWO,
        TWO_MORE,
        0,
    ),
    (
        "function f(a, b) { let p = null; for (let i = 0; i < 5; i++) { p = new P(p, i); } return p; } function P(x, y) { this.x = x; this.y = y; }",
        TWO,
        TWO_MORE,
        0,
    ),
    (
        "function f(a, b) { return new P(a, b); } function P(x, y) { this.x = x; if (x > 2) { this.y = y; } }",
        TWO,
        TWO_MORE,
        1,
    ),
    (
        "function f(a, b) { return new P(a, b); } function P(x, y) { this.x = x; this.y = this.k; }",
        TWO,
        TWO_MORE,
        0,
    ),
    (
        "function f(a, b) { return new P(a, b); } function P(x, y) { this.x = x; this.y = this; }",
        TWO,
        TWO_MORE,
        1,
    ),
    (
        "function f(a, b) { return new P(a, b); } function P(x, y) { this.x = x; return y; }",
        &[&[N(1.0), N(2.0)]],
        &[&[N(1.0), POINT], &[N(1.0), U], &[N(1.0), S("t")]],
        1,
    ),
    (
        "function f(a, b) { return new P(a, b); } function P(x, y) { this.x = x; return 5; }",
        TWO,
        TWO_MORE,
        0,
    ),
    (
        "function f(a, b) { a(b); let p = new P(b, 1); return p.other; } function P(x, y) { this.x = x; this.y = y; }",
        &[&[F("id"), N(1.0)]],
        &[
            &[F("reform"), F("P")],
            &[F("slow"), F("P")],
            &[F("extend"), N(1.0)],
            &[F("spoil"), N(1.0)],
        ],
        1,
    ),
    (
        "function f(a, b) { let p = new a(b, 1); return p; } function P(x, y) { this.x = x; this.y = y; } function Q(x, y) { this.y = y; this.x = x; }",
        &[&[F("P"), N(1.0)]],
        &[&[F("Q"), N(2.0)], &[F("id"), N(1.0)], &[N(1.0), N(1.0)]],
        0,
    ),
    (
        "function f(a, b) { let p = new P(a, b); let q = id(p); return p.x + q.x; } function P(x, y) { this.x = x; this.y = y; }",
        TWO,
        TWO_MORE,
        1,
    ),
];
