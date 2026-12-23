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
    // A check after a store, and a store that can need the barrier.
    (
        "function f(o, i) { g(o, i); return o.x; } function g(p, q) { p.x = 1; p.y = q + 1; }",
        POINTS,
        OTHERS,
        1,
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
    // Not in the graph: `this`, the arguments object, `new.target`, a call, a loop, a handler, a throw, a
    // string constant, more than 30 instructions, a class constructor, the function itself.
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
        "function f(o, i) { return g(i); } function g(a) { if (a > 1) return a; throw a; }",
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
        "function f(o, i) { return g(i); } function g(a) { return a + a * a + a * a * a + a - a * 2 + a * 3 - a * 4 + a * 5 - a * 6 + a * 7; }",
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
    // A leaf that calls a leaf: rule T8.
    (
        "function f(o, i) { return g(i); } function g(a) { return h(a) + 1; } function h(a) { return a * 2; }",
        POINTS,
        OTHERS,
        1,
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
    // Methods that read `this`: they stay calls.
    (
        "methods",
        "function f(o, n) { var s = 0; for (var i = 0; i < n; i++) s = s + o.scale(i); return s; } function size(k) { return this.x * k + this.y; }",
        &[&[
            P(&[("x", N(3.0)), ("y", N(4.0)), ("scale", F("size"))]),
            N(6.0),
        ]],
    ),
];
