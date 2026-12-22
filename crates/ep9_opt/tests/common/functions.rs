//! The functions that more than one test compiles, with the arguments that T0 ran them with.

use super::check::{A, A::*};
use ep9_facts::ElementsKind;

/// Source, the function in it, and the arguments of the training.
pub type Row = (&'static str, u32, &'static [&'static [A]]);

const INTS: A = L(&[1.0, 2.0, 3.0]);
const DOUBLES: A = L(&[0.5, 1.5]);
const POINT: A = O(&[("x", N(1.0)), ("y", N(2.0)), ("z", N(3.0))]);
const DIGITS: A = L(&[268_435_455.0, 1.0, 77_777_777.0, 0.0, 268_000_000.0]);
const OTHER_DIGITS: A = L(&[1.0, 268_435_455.0, 3.0, 4.0, 5.0]);
const ZEROS: A = L(&[0.0; 16]);
const GRID: A = L(&[
    0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, 8.5, 9.5, 10.5, 11.5, 12.5, 13.5, 14.5, 15.5,
]);

/// The functions of `golden/graphs.txt`.
pub const GOLDEN: &[Row] = &[
    // Constants and moves.
    ("function f() { return 1.5; }", 1, &[&[]]),
    (
        "function f(a, b) { var c = a; a = b; return c; }",
        1,
        &[&[N(1.0), N(2.0)]],
    ),
    // Arithmetic.
    (
        "function f(a, b) { return a + b; }",
        1,
        &[&[N(1.0), N(2.0)]],
    ),
    (
        "function f(a, b) { return a + b; }",
        1,
        &[&[N(0.5), N(2.0)]],
    ),
    (
        "function f(a, b) { return a + b; }",
        1,
        &[&[S("s"), N(2.0)]],
    ),
    (
        "function f(a, b) { return (a * b - a) / b; }",
        1,
        &[&[N(6.0), N(2.0)]],
    ),
    ("function f(a) { return -a; }", 1, &[&[N(6.0)]]),
    (
        "function f(a, b) { return a % b; }",
        1,
        &[&[N(6.0), N(4.0)]],
    ),
    (
        "function f(a, b) { return a % b; }",
        1,
        &[&[N(6.5), N(4.0)]],
    ),
    (
        "function f(a) { return (a | 0) + (a >>> 5) + ~a; }",
        1,
        &[&[N(6.5)]],
    ),
    ("function f(a) { return a >>> 0; }", 1, &[&[N(-1.0)]]),
    // Compares and branches.
    (
        "function f(a, b) { if (a < b) return a; return b; }",
        1,
        &[&[N(6.0), N(4.0)]],
    ),
    (
        "function f(a, b) { return a < b || a === 1.5; }",
        1,
        &[&[N(6.5), N(4.0)]],
    ),
    (
        "function f(a) { return a == null ? 1 : a; }",
        1,
        &[&[N(6.5)]],
    ),
    (
        "function f(a) { if (a) return 1; return 0.5; }",
        1,
        &[&[N(6.5)]],
    ),
    // Loops.
    (
        "function f(n) { var s = 0; for (var i = 0; i < n; i++) s = s + i; return s; }",
        1,
        &[&[N(6.0)]],
    ),
    (
        "function f(n, x) { for (var i = 0; i < n; i++) x = x * 0.5; return x; }",
        1,
        &[&[N(6.0), N(1.0)]],
    ),
    (
        "function f(a, b) { while (b) { var t = a % b; a = b; b = t; } return a; }",
        1,
        &[&[N(6.0), N(4.0)]],
    ),
    (
        "function f(n) { var s = 0; for (var i = 0; i < n; i++) for (var j = 0; j < i; j++) s = s ^ j; return s; }",
        1,
        &[&[N(4.0)]],
    ),
    // Arrays.
    ("function f(a, i) { return a[i]; }", 1, &[&[INTS, N(1.0)]]),
    (
        "function f(a) { var s = 0; for (var i = 0; i < a.length; i++) s = s + a[i]; return s; }",
        1,
        &[&[DOUBLES]],
    ),
    (
        "function f(a, k) { for (var i = 0; i < a.length; i++) a[i] = a[i] * k; }",
        1,
        &[&[DOUBLES, N(0.5)]],
    ),
    (
        "function f(a, v) { a[0] = v; return a[0]; }",
        1,
        &[&[INTS, S("s")]],
    ),
    (
        "function f(a) { return a[0]; }",
        1,
        &[&[K(ElementsKind::HoleyInt32, &[Hole])]],
    ),
    // Fields.
    ("function f(o) { return o.x + o.z; }", 1, &[&[POINT]]),
    (
        "function f(o, n) { var s = 0; for (var i = 0; i < n; i++) s = s + o.x; return s; }",
        1,
        &[&[POINT, N(2.0)]],
    ),
    (
        "function f(o) { return o.x; }",
        1,
        &[&[POINT], &[O(&[("x", N(1.0))])]],
    ),
    // Steps, calls, handlers.
    (
        "function f(a, b) { var c = a + 1; id(c); return c + b; }",
        1,
        &[&[N(1.0), N(2.0)]],
    ),
    (
        "function f(a) { var x = 0; try { x = a + 1; boom(x); } catch (e) { x = e; } return x; }",
        1,
        &[&[N(1.0)]],
    ),
    (
        "function f(a) { if (a > 3) throw a; return a; }",
        1,
        &[&[N(1.0)]],
    ),
    // Contexts.
    (
        "function g() { let c = 1; function f(a) { return a + c; } return f; }",
        2,
        &[&[N(1.0)]],
    ),
    (
        "function g() { var d; function h() { var c; function f(a) { c = a; return c + d; } } }",
        3,
        &[&[N(1.0)]],
    ),
];

/// Loops of the kind that T2 is for. The first two are the shape of the hot loops of crypto (28 bits in a
/// digit) and of navier-stokes (one step of a relaxation).
pub const KERNELS: &[(&str, Row)] = &[
    (
        "digits",
        (
            "function f(p, q, n, x) { var c = 0, lo = x & 16383, hi = x >> 14; for (var i = 0; i < n; i++) { var l = p[i] & 16383, h = p[i] >> 14, m = hi * l + h * lo; l = lo * l + ((m & 16383) << 14) + q[i] + c; c = (l >> 28) + (m >> 14) + hi * h; q[i] = l & 268435455; } return c; }",
            1,
            &[&[DIGITS, OTHER_DIGITS, N(5.0), N(190_000_000.0)]],
        ),
    ),
    (
        "relax",
        (
            "function f(x, y, n, a, c) { for (var k = 0; k < 4; k++) for (var j = 1; j < n - 1; j++) { var row = j * n; var last = x[row]; for (var i = 1; i < n - 1; i++) { var at = row + i; last = x[at] = (y[at] + a * (last + x[at + 1] + x[at - n] + x[at + n])) / c; } } return x[n + 1]; }",
            1,
            &[&[GRID, GRID, N(4.0), N(0.25), N(2.5)]],
        ),
    ),
    (
        "sieve",
        (
            "function f(a, n) { var count = 0; for (var i = 2; i < n; i++) { if (a[i] === 0) { count++; for (var j = i * 2; j < n; j += i) a[j] = 1; } } return count; }",
            1,
            &[&[ZEROS, N(16.0)]],
        ),
    ),
    (
        "sort",
        (
            "function f(a) { for (var i = a.length - 1; i > 0; i--) for (var j = 0; j < i; j++) if (a[j] > a[j + 1]) { var t = a[j]; a[j] = a[j + 1]; a[j + 1] = t; } return a[0]; }",
            1,
            &[&[L(&[5.0, 1.0, 4.0, 2.0, 3.0])]],
        ),
    ),
    (
        "escape",
        (
            "function f(a, b, n) { var x = 0, y = 0, i = 0; while (i < n && x * x + y * y < 4) { var t = x * x - y * y + a; y = 2 * x * y + b; x = t; i++; } return i; }",
            1,
            &[&[N(0.3), N(0.5), N(30.0)]],
        ),
    ),
    (
        "hash",
        (
            "function f(a, n) { var h = 5381; for (var k = 0; k < n; k++) for (var i = 0; i < a.length; i++) h = ((h << 5) + h ^ a[i]) & 67108863; return h >>> 1; }",
            1,
            &[&[INTS, N(3.0)]],
        ),
    ),
    (
        "field",
        (
            "function f(o, n) { var s = 0; for (var i = 0; i < n; i++) if (i & 1) s += o.x * o.z; else s -= o.y; return s; }",
            1,
            &[&[POINT, N(9.0)]],
        ),
    ),
    (
        "closure",
        (
            "function g() { var c = 1; let d = 2; function f(n) { var s = 0; for (var i = 0; i < n; i++) s += c * i + d; return s; } return f; }",
            2,
            &[&[N(9.0)]],
        ),
    ),
    (
        "mixed",
        (
            "function f(a, n) { var s = 0; for (var i = 0; i < n; i++) { s += a[i & 1]; if (i % 4 === 3) id(s); } return s; }",
            1,
            &[&[DOUBLES, N(9.0)]],
        ),
    ),
];
