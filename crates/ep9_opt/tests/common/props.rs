//! Functions with named properties, globals and string lengths, for the requests with live ids.

use super::check::{A, A::*};
use ep9_facts::ElementsKind;

/// Source, the arguments of the training, and other arguments.
pub type Row = (
    &'static str,
    &'static [&'static [A]],
    &'static [&'static [A]],
);

const POINT: A = O(&[("x", N(1.0)), ("y", N(2.0)), ("z", N(3.0))]);
const NAMED: A = O(&[("x", S("s")), ("y", N(2.5)), ("z", Null)]);
const TURNED: A = O(&[("y", N(2.0)), ("z", N(3.0)), ("x", N(1.0))]);
const SHORT: A = O(&[("x", N(7.5))]);
const EMPTY: A = O(&[]);
const CHILD: A = P(&[("x", N(1.0)), ("y", N(2.0)), ("z", N(3.0))]);
const BARE: A = P(&[]);
const OWN_K: A = P(&[("k", N(9.0)), ("w", N(1.0))]);
/// `x` is where [`POINT`] has it, and it is a string.
const TEXT_X: A = P(&[("x", S("s"))]);
const ITEMS: A = L(&[4.0, 5.0, 6.0]);
const ROW: A = K(ElementsKind::PackedElements, &[CHILD, CHILD, CHILD]);
const MIXED: A = K(ElementsKind::PackedElements, &[CHILD, TURNED, CHILD]);
const ANY: &[&[A]] = &[
    &[POINT, N(1.0)],
    &[NAMED, S("t")],
    &[TURNED, U],
    &[SHORT, N(0.5)],
    &[EMPTY, Null],
    &[CHILD, B(true)],
    &[BARE, N(-3.0)],
    &[OWN_K, POINT],
    &[ITEMS, N(1.0)],
    &[S("text"), N(1.0)],
    &[N(5.0), N(1.0)],
    &[U, N(1.0)],
    &[Null, N(1.0)],
];

/// A change in one of the first loops: `n` is the number of it.
const CHANGED: &[&[A]] = &[
    &[CHILD, N(2.0)],
    &[CHILD, N(0.0)],
    &[OWN_K, N(1.0)],
    &[POINT, N(2.0)],
    &[TURNED, N(1.0)],
];

/// The small functions.
pub const PROPS: &[Row] = &[
    // Loads of own fields: in the object, out of line, one place in two shapes, two places.
    ("function f(o) { return o.x; }", &[&[POINT]], ANY),
    ("function f(o) { return o.z; }", &[&[POINT]], ANY),
    (
        "function f(o) { return o.x + o.y * o.x; }",
        &[&[POINT], &[SHORT]],
        ANY,
    ),
    ("function f(o) { return o.x; }", &[&[POINT], &[TURNED]], ANY),
    (
        "function f(o) { return o.y; }",
        &[&[POINT], &[TURNED], &[SHORT], &[CHILD]],
        ANY,
    ),
    // Prototypes and missing properties.
    ("function f(o) { return o.k; }", &[&[CHILD]], ANY),
    ("function f(o) { return o.k + o.n; }", &[&[BARE]], ANY),
    ("function f(o) { return o.far; }", &[&[BARE]], ANY),
    (
        "function f(o) { return o.none === undefined ? 1 : 2; }",
        &[&[CHILD]],
        ANY,
    ),
    (
        "function f(o) { return o.k; }",
        &[&[CHILD], &[OWN_K], &[POINT]],
        ANY,
    ),
    (
        "function f(o, v) { o.m(v); return o.far(o.p); }",
        &[&[CHILD, N(1.0)]],
        ANY,
    ),
    // The prototype changes: a value, a new property, an accessor.
    (
        "function f(o, n) { var s = 0; for (var i = 0; i < 6; i++) { s = s + o.k; if (i === n) poke(); } return s; }",
        &[&[CHILD, N(9.0)], &[CHILD, N(2.0)]],
        CHANGED,
    ),
    (
        "function f(o, n) { var s = 0; for (var i = 0; i < 6; i++) { s = s + o.k; if (i === n) extend(); } return s; }",
        &[&[CHILD, N(9.0)]],
        CHANGED,
    ),
    (
        "function f(o, n) { var s = 0; for (var i = 0; i < 6; i++) { s = s + o.n; if (i === n) shadow(); } return s; }",
        &[&[CHILD, N(9.0)]],
        CHANGED,
    ),
    (
        "function f(o, n) { var s = 0; for (var i = 0; i < 6; i++) { if (o.none === undefined) s = s + 1; if (i === n) shadow(); } return s; }",
        &[&[CHILD, N(9.0)]],
        CHANGED,
    ),
    (
        "function f(o, n) { for (var i = 0; i < 4; i++) { if (i === n) setter(); o.w = i; } return o.w; }",
        &[&[CHILD, N(9.0)]],
        CHANGED,
    ),
    // Stores: each kind of field, with values that fit and values that do not.
    (
        "function f(o, v) { o.x = v; return o.x; }",
        &[&[POINT, N(5.0)]],
        ANY,
    ),
    (
        "function f(o, v) { o.x = v; o.z = v; }",
        &[&[POINT, N(5.5)]],
        ANY,
    ),
    (
        "function f(o, v) { o.x = v; o.z = o; }",
        &[&[NAMED, S("u")]],
        ANY,
    ),
    (
        "function f(o, v) { o.y = v; o.z = v; return o.y; }",
        &[&[POINT, S("u")], &[POINT, N(1.0)]],
        ANY,
    ),
    (
        "function f(o, v) { o.y = v; return o.x; }",
        &[&[POINT, N(1.0)], &[TURNED, N(1.0)]],
        ANY,
    ),
    (
        "function f(o, v) { o.y = v + 1; o.x = v * 0.5; o.z = v < 3; return o.y; }",
        &[&[POINT, N(4.0)], &[POINT, N(1.0)]],
        ANY,
    ),
    // Two shapes with the field at one place: it takes int32 values in one, and strings in the other.
    (
        "function f(o, v) { o.x = v; return o.x; }",
        &[&[POINT, N(5.0)], &[TEXT_X, S("u")]],
        &[&[POINT, S("t")], &[TEXT_X, N(1.0)], &[POINT, N(0.5)]],
    ),
    // Two names for one object: a store ends what is known about the same field of the other name.
    (
        "function f(o, p) { var a = o.x; p.x = a + 1; var b = o.x; o.y = b; p.z = o.y; return a + b * 10 + o.z * 100; }",
        &[&[POINT, POINT]],
        &[&[POINT, Same(0)], &[POINT, SHORT], &[TURNED, POINT]],
    ),
    (
        "function f(o, p, v) { var a = o.y; p.y = v; return a + o.y; }",
        &[&[POINT, TURNED, N(5.0)], &[POINT, POINT, N(6.0)]],
        &[&[POINT, Same(0), N(7.0)], &[TURNED, Same(0), N(7.0)]],
    ),
    (
        "function f(o, p, n) { var s = 0; for (var i = 0; i < n; i++) { s = s + o.y; p.y = i; } return s; }",
        &[&[POINT, TURNED, N(3.0)], &[POINT, POINT, N(3.0)]],
        &[&[POINT, Same(0), N(5.0)], &[TURNED, Same(0), N(5.0)]],
    ),
    // The other object is the prototype of the first one: one shape, and two of them.
    (
        "function f(o, h, v) { var a = o.k; h.k = v; return a + o.k; }",
        &[&[CHILD, Proto, N(1.0)]],
        &[&[CHILD, Proto, N(7.0)], &[OWN_K, Proto, N(7.0)]],
    ),
    (
        "function f(o, h, v) { var a = o.k; h.k = v; return a + o.k; }",
        &[&[CHILD, Proto, N(1.0)], &[OWN_K, Proto, N(2.0)]],
        &[&[CHILD, Proto, N(7.0)], &[OWN_K, Proto, N(7.0)]],
    ),
    (
        "function f(o) { var p = o, s = 0; for (var i = 0; i < 4; i++) { s = s + o.x; p.x = s; s = s + o.y; } return s; }",
        &[&[POINT]],
        ANY,
    ),
    // New fields.
    (
        "function f(o, v) { o.a = v; o.b = v; o.c = v; return o.a + o.c; }",
        &[&[EMPTY, N(1.0)]],
        ANY,
    ),
    (
        "function f(o, v) { o.w = v; return o.w; }",
        &[&[CHILD, N(1.0)]],
        ANY,
    ),
    (
        "function f(o, v) { o.q = o; o.r = v; o.x = o.r; return o.q === o; }",
        &[&[CHILD, S("u")]],
        ANY,
    ),
    (
        "function f(a, b) { var o = { x: a, y: b }; o.z = a; return o.x + o.y + o.z; }",
        &[&[N(1.0), N(2.0)], &[N(1.5), N(2.0)]],
        ANY,
    ),
    (
        "function f(a, b) { var s = 0; for (var i = 0; i < 4; i++) { var o = {}; o.x = i; o.y = a; o.z = b; s = s + o.x; } return s; }",
        &[&[N(1.0), S("u")]],
        ANY,
    ),
    // Frozen objects, dictionaries, another prototype.
    (
        "function f(o, v) { o.x = v; return o.x; }",
        &[&[POINT, N(5.0)], &[TURNED, N(1.0)]],
        ANY,
    ),
    (
        "function f(o, n) { var s = 0; for (var i = 0; i < 5; i++) { if (i === n) freeze(o); o.x = i; s = s + o.x; } return s; }",
        &[&[CHILD, N(9.0)], &[CHILD, N(2.0)]],
        CHANGED,
    ),
    (
        "function f(o, n) { var s = 0; for (var i = 0; i < 5; i++) { if (i === n) drop(o); s = s + o.y; o.y = i; } return s; }",
        &[&[CHILD, N(9.0)], &[CHILD, N(2.0)]],
        CHANGED,
    ),
    (
        "function f(o, n) { var s = 0; for (var i = 0; i < 5; i++) { if (i === n) reproto(o); s = s + o.n; o.x = s; } return s; }",
        &[&[CHILD, N(9.0)]],
        CHANGED,
    ),
    // A shape that changes in a loop.
    (
        "function f(o, n) { var s = 0; for (var i = 0; i < 5; i++) { if (i === n) o.late = 1; s = s + o.x; } return s; }",
        &[&[POINT, N(9.0)], &[POINT, N(2.0)]],
        CHANGED,
    ),
    // Lengths.
    ("function f(o) { return o.length; }", &[&[S("text")]], ANY),
    (
        "function f(o) { return o.length; }",
        &[&[S("text")], &[ITEMS]],
        ANY,
    ),
    ("function f(o) { return o.length; }", &[&[ITEMS]], ANY),
    (
        "function f(o) { return o.length; }",
        &[&[ITEMS], &[POINT]],
        ANY,
    ),
    // Globals.
    ("function f(v) { return gx + gy + lx; }", &[&[N(1.0)]], ANY),
    (
        "function f(v) { gx = v; lx = v; gy = gx; return lx; }",
        &[&[N(1.0)], &[S("u")]],
        ANY,
    ),
    (
        "function f(v) { var s = 0; for (var i = 0; i < 5; i++) { if (i === v) hide(); s = s + gx; gx = i; } return s; }",
        &[&[N(9.0)]],
        &[&[N(2.0)], &[N(0.0)]],
    ),
    (
        "function f(v) { if (v > 3) return later; return typeof gx + typeof none; }",
        &[&[N(1.0)]],
        &[&[N(4.0)], &[S("u")]],
    ),
    (
        "function f(v) { if (v > 3) later = v; made = v; return made; }",
        &[&[N(1.0)]],
        &[&[N(4.0)], &[S("u")]],
    ),
    // Objects in arrays, and stores into arrays between two loads.
    (
        "function f(a, v) { var s = 0; for (var i = 0; i < a.length; i++) { var o = a[i]; o.x = o.x + 1; s = s + o.x * o.y; a[i] = o; s = s + o.y; } return s; }",
        &[&[ROW, N(1.0)]],
        &[&[MIXED, N(1.0)], &[ITEMS, N(1.0)]],
    ),
];

/// Source and arguments of loops with the field accesses of four benchmark programs. The code is not
/// theirs: a scheduler with packets in a list, constraints with a direction, vectors as objects, and
/// bodies that a solver moves.
pub const PROP_KERNELS: &[(&str, &str, &[&[A]])] = &[
    (
        "tasks",
        "function f(t, q, n) { var hold = 0; for (var i = 0; i < n; i++) { if (t.link === null) { q.v1 = (q.v1 * 7 + 3) & 255; } else { q.v1 = q.v1 ^ 13; } if ((q.v1 & 1) === 0) { q.v2 = q.v2 >> 1; hold = hold + 1; } else { q.v2 = (q.v2 >> 1) ^ 53256; } t.state = t.state | 2; t.count = t.count + 1; if (t.priority > q.v1) t.queue = q; } return hold + t.count; }",
        &[&[
            O(&[
                ("link", Null),
                ("id", N(1.0)),
                ("priority", N(100.0)),
                ("queue", Null),
                ("state", N(0.0)),
                ("count", N(0.0)),
            ]),
            O(&[("v1", N(1.0)), ("v2", N(39_381.0))]),
            N(9.0),
        ]],
    ),
    (
        "constraints",
        "function f(list, scale, off) { var sum = 0; for (var i = 0; i < list.length; i++) { var c = list[i]; var out = c.direction > 0 ? c.v2 : c.v1; var from = c.direction > 0 ? c.v1 : c.v2; out.value = from.value * scale.value + off.value; out.stay = from.stay && scale.stay; out.mark = from.mark + 1; sum = sum + out.value; } return sum; }",
        &[&[
            K(
                ElementsKind::PackedElements,
                &[
                    O(&[
                        (
                            "v1",
                            O(&[("value", N(1.0)), ("mark", N(0.0)), ("stay", B(true))]),
                        ),
                        (
                            "v2",
                            O(&[("value", N(2.0)), ("mark", N(0.0)), ("stay", B(true))]),
                        ),
                        ("direction", N(1.0)),
                    ]),
                    O(&[
                        (
                            "v1",
                            O(&[("value", N(3.0)), ("mark", N(0.0)), ("stay", B(true))]),
                        ),
                        (
                            "v2",
                            O(&[("value", N(4.0)), ("mark", N(0.0)), ("stay", B(true))]),
                        ),
                        ("direction", N(-1.0)),
                    ]),
                ],
            ),
            O(&[("value", N(10.0)), ("mark", N(0.0)), ("stay", B(true))]),
            O(&[("value", N(1000.0)), ("mark", N(0.0)), ("stay", B(true))]),
        ]],
    ),
    (
        "vectors",
        "function f(ray, ball, n) { var hits = 0; for (var i = 0; i < n; i++) { var p = ray.position, d = ray.direction, c = ball.position; var x = p.x - c.x, y = p.y - c.y, z = p.z - c.z; var b = x * d.x + y * d.y + z * d.z; var e = x * x + y * y + z * z - ball.radius * ball.radius; if (b * b - e > 0) hits = hits + 1; p.x = p.x + d.x * 0.5; p.y = p.y + d.y * 0.5; p.z = p.z + d.z * 0.5; } return hits; }",
        &[&[
            O(&[
                (
                    "position",
                    P(&[("x", N(0.5)), ("y", N(0.25)), ("z", N(-5.5))]),
                ),
                (
                    "direction",
                    P(&[("x", N(0.1)), ("y", N(0.2)), ("z", N(0.9))]),
                ),
            ]),
            O(&[
                (
                    "position",
                    P(&[("x", N(0.5)), ("y", N(1.5)), ("z", N(2.5))]),
                ),
                ("radius", N(2.5)),
            ]),
            N(9.0),
        ]],
    ),
    (
        "bodies",
        "function f(a, b, m, n) { for (var i = 0; i < n; i++) { var va = a.velocity, vb = b.velocity; var dx = vb.x - va.x, dy = vb.y - va.y; var vn = dx * m.x + dy * m.y; var p = -m.mass * (vn - m.bias); var old = m.sum; m.sum = old + p > 0 ? old + p : 0; p = m.sum - old; va.x = va.x - a.inverse * p * m.x; va.y = va.y - a.inverse * p * m.y; vb.x = vb.x + b.inverse * p * m.x; vb.y = vb.y + b.inverse * p * m.y; a.turn = a.turn - a.spin * (m.x * p - m.y * p); b.turn = b.turn + b.spin * (m.x * p - m.y * p); } return a.velocity.x + b.turn; }",
        &[&[
            O(&[
                ("velocity", P(&[("x", N(0.5)), ("y", N(0.25))])),
                ("inverse", N(0.5)),
                ("turn", N(0.75)),
                ("spin", N(0.125)),
            ]),
            O(&[
                ("velocity", P(&[("x", N(-0.5)), ("y", N(1.25))])),
                ("inverse", N(1.5)),
                ("turn", N(0.25)),
                ("spin", N(0.375)),
            ]),
            O(&[
                ("x", N(0.6)),
                ("y", N(0.8)),
                ("mass", N(1.5)),
                ("bias", N(0.1)),
                ("sum", N(0.5)),
            ]),
            N(9.0),
        ]],
    ),
    (
        "build",
        "function f(n, a, b) { var last = null; for (var i = 0; i < n; i++) { var o = { x: i, y: a }; o.next = last; o.w2 = b; last = o; } return last.x + last.next.x; }",
        &[&[N(5.0), N(1.5), S("s")]],
    ),
    (
        "method",
        "function f(o) { o.count = o.count + o.k; o.m(o.count); return o.count; }",
        &[&[P(&[("count", N(1.0))])]],
    ),
];
