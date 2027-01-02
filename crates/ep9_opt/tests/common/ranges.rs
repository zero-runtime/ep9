//! Functions whose int32 operations and indexes need no check, or seem to need none.

use super::check::{A, A::*};
use ep9_facts::ElementsKind;

/// Source, the arguments of the training, other arguments; then how many int32 operations have fewer checks
/// than before, and how many element ops have no test by the length.
pub type Row = (
    &'static str,
    &'static [&'static [A]],
    &'static [&'static [A]],
    [usize; 2],
);

const MAX: A = N(2_147_483_647.0);
const LAST: A = N(2_147_483_646.0);
const LOW: A = N(-2_147_483_648.0);
const INTS: A = L(&[3.0, 1.0, 2.0, 5.0]);
const HALVES: A = L(&[0.5, 1.5, 2.5]);
const HOLES: A = K(ElementsKind::HoleyElements, &[N(1.0), Hole, S("h"), N(2.0)]);
const EMPTY: A = L(&[]);

const ONE: &[&[A]] = &[&[N(5.0)]];
const ANY1: &[&[A]] = &[
    &[N(0.0)],
    &[N(-0.0)],
    &[N(-1.0)],
    &[N(-7.0)],
    &[N(6.0)],
    &[MAX],
    &[LAST],
    &[LOW],
    &[N(0.5)],
    &[N(2_147_483_650.0)],
    &[S("3")],
    &[U],
];
const TWO: &[&[A]] = &[&[N(5.0), N(3.0)]];
const ANY2: &[&[A]] = &[
    &[N(0.0), N(-1.0)],
    &[N(-3.0), N(0.0)],
    &[N(-0.0), N(4.0)],
    &[N(-6.0), N(3.0)],
    &[N(-6.0), N(-3.0)],
    &[MAX, N(1.0)],
    &[MAX, MAX],
    &[LAST, MAX],
    &[LOW, N(-1.0)],
    &[LOW, MAX],
    &[N(3.0), LOW],
    &[N(65_536.0), N(65_536.0)],
    &[N(1.0), N(33.0)],
    &[N(1.5), N(2.0)],
    &[N(4.0), S("2")],
];
const LIST: &[&[A]] = &[&[INTS, N(2.0)]];
const LISTS: &[&[A]] = &[
    &[INTS, N(0.0)],
    &[INTS, N(-1.0)],
    &[INTS, N(1.0)],
    &[INTS, N(9.0)],
    &[HALVES, N(1.0)],
    &[HOLES, N(1.0)],
    &[EMPTY, N(1.0)],
    &[S("text"), N(1.0)],
    &[INTS, U],
    &[U, N(1.0)],
];
const PAIR: &[&[A]] = &[&[INTS, INTS, N(2.0)]];
const PAIRS: &[&[A]] = &[
    &[INTS, EMPTY, N(1.0)],
    &[INTS, HALVES, N(1.0)],
    &[HALVES, INTS, N(0.0)],
    &[INTS, Same(0), N(1.0)],
    &[EMPTY, INTS, N(2.0)],
];

/// The functions.
pub const RANGES: &[Row] = &[
    // Counters, up and down; the ends of int32.
    (
        "function f(n) { var s = 0; for (var i = 0; i < n && i < 9; i++) s ^= i; return s; }",
        ONE,
        ANY1,
        [1, 0],
    ),
    (
        "function f(n) { var s = 0; for (var i = n - 3; i < n; i++) s ^= i; return s; }",
        ONE,
        ANY1,
        [1, 0],
    ),
    (
        "function f(n) { var s = 0; for (var i = n - 3; i <= n; i++) s ^= i; return s; }",
        ONE,
        ANY1,
        [0, 0],
    ),
    (
        "function f(n) { var s = 0; for (var i = 9; i > 0; i -= 2) s += i; return s + n; }",
        ONE,
        ANY1,
        [1, 0],
    ),
    (
        "function f(n) { var s = 0; for (var i = 9; i--;) s ^= i; return s + n; }",
        ONE,
        ANY1,
        [0, 0],
    ),
    (
        "function f(n) { var s = 0; for (var i = n; i !== 0 && s < 9; i--) s++; return i; }",
        ONE,
        ANY1,
        [1, 0],
    ),
    (
        "function f(n) { var s = 0; for (var i = 0; i < 4; i++) for (var j = i; j < 4; j++) s ^= i * j; return s + n; }",
        ONE,
        ANY1,
        [3, 0],
    ),
    // Masks, shifts, remainders.
    (
        "function f(x) { return (x & 1023) * (x >>> 20) + 1; }",
        ONE,
        ANY1,
        [2, 0],
    ),
    (
        "function f(x) { return (x & 1023) * (x >> 14); }",
        ONE,
        ANY1,
        [1, 0],
    ),
    (
        "function f(x) { return (x & 65535) * (x & 65535); }",
        ONE,
        ANY1,
        [1, 0],
    ),
    (
        "function f(x) { return (x >> 1) + (x >> 2); }",
        ONE,
        ANY1,
        [1, 0],
    ),
    (
        "function f(x) { return (x >> 1) - (x >> 1) + (x | 7) % 5; }",
        ONE,
        ANY1,
        [1, 0],
    ),
    (
        "function f(x) { return (x & 255) % 8 + (x & 255) % 7; }",
        ONE,
        ANY1,
        [2, 0],
    ),
    (
        "function f(x, y) { return (x & 255) % y; }",
        TWO,
        ANY2,
        [0, 0],
    ),
    (
        "function f(x, y) { return (x & 255) % (y | 1); }",
        TWO,
        ANY2,
        [0, 0],
    ),
    (
        "function f(x, y) { return (x & 255) % ((y & 7) + 1) + (x & 255) % -3; }",
        TWO,
        ANY2,
        [4, 0],
    ),
    (
        "function f(x) { return (x & 255) >>> 0; }",
        ONE,
        ANY1,
        [1, 0],
    ),
    (
        "function f(x, y) { return (x & 255) >>> y; }",
        TWO,
        ANY2,
        [1, 0],
    ),
    (
        "function f(x, y) { return x >>> y; }",
        &[&[N(-5.0), N(3.0)]],
        ANY2,
        [0, 0],
    ),
    // What a compare says about both sides.
    (
        "function f(x, y) { if (x < y) return y - 1; return x + 1; }",
        TWO,
        ANY2,
        [1, 0],
    ),
    (
        "function f(x, y) { if (x > y) return y + 1; return x - 1; }",
        TWO,
        ANY2,
        [1, 0],
    ),
    (
        "function f(x, y) { if (!(x >= y)) return x + 1; return y; }",
        TWO,
        ANY2,
        [1, 0],
    ),
    (
        "function f(x, y) { if (x === 7) return x + 1 + y; return x - 1; }",
        TWO,
        ANY2,
        [1, 0],
    ),
    (
        "function f(x) { if (x > 0 && x !== 1) return 100 - x; return x; }",
        ONE,
        ANY1,
        [1, 0],
    ),
    (
        "function f(x) { if (x >= -5) if (x <= 5) return x * x + x; return 0; }",
        &[&[N(4.0)]],
        ANY1,
        [2, 0],
    ),
    (
        "function f(x) { if (x > -100) return Math.abs(x); return 0; }",
        ONE,
        ANY1,
        [1, 0],
    ),
    // -0: a use that can tell it, and uses that can not.
    (
        "function f(x, y) { return x * (y & 3); }",
        TWO,
        ANY2,
        [0, 0],
    ),
    (
        "function f(x, y) { return (x * (y & 3)) | 0; }",
        TWO,
        ANY2,
        [1, 0],
    ),
    (
        "function f(x, y) { return (x >> 9) * (y & 3) & 255; }",
        TWO,
        ANY2,
        [1, 0],
    ),
    (
        "function f(x, y) { return 1 / ((x >> 9) * (y & 3)); }",
        &[&[N(5000.0), N(3.0)]],
        ANY2,
        [1, 0],
    ),
    (
        "function f(x, y) { return ((x >> 9) * (y & 3) < 1) ? 1 : 2; }",
        TWO,
        ANY2,
        [1, 0],
    ),
    (
        "function f(x, y) { return (x >> 9) * (y & 3) + (y & 7); }",
        TWO,
        ANY2,
        [2, 0],
    ),
    (
        "function f(x, y) { return (x >> 9) * (y & 3) + (x >> 9) * (y & 1); }",
        TWO,
        ANY2,
        [3, 0],
    ),
    (
        "function f(x, y) { return (x >> 9) * (y & 3) + (x >> 9) * (y & 3); }",
        TWO,
        ANY2,
        [2, 0],
    ),
    (
        "function f(x, y) { return (y & 7) - (x >> 9) * (y & 3); }",
        TWO,
        ANY2,
        [2, 0],
    ),
    (
        "function f(x, y) { return (x >> 9) * (y & 3) - (y & 7); }",
        TWO,
        ANY2,
        [2, 0],
    ),
    (
        "function f(x, y) { var t = (x >> 9) * (y & 3); if (x > 3) t = t + 1; return t; }",
        TWO,
        ANY2,
        [2, 0],
    ),
    // -0 through one more operation that keeps it.
    (
        "function f(x, y) { return 1 / ((x & 3) * ((y & 7) - 8) * 3); }",
        TWO,
        ANY2,
        [3, 0],
    ),
    (
        "function f(x, y) { return 1 / ((x & 3) * ((y & 7) - 8) / 5); }",
        TWO,
        ANY2,
        [2, 0],
    ),
    (
        "function f(x, y) { return 1 / ((x & 0) * ((y & 7) - 3) % 3); }",
        TWO,
        ANY2,
        [3, 0],
    ),
    (
        "function f(x, y) { var m = Math.min(x, y); return m + 1 / Math.min((x & 3) * ((y & 7) - 8), 5); }",
        TWO,
        ANY2,
        [2, 0],
    ),
    (
        "function f(x, y) { var m = Math.max(x, y); return m + 1 / Math.max((x & 3) * ((y & 7) - 8), -5); }",
        TWO,
        ANY2,
        [2, 0],
    ),
    // The opposite of a compare, with calls between the two and the branch.
    (
        "function f(x, y) { var c = x < y; id(1); var d = !c; id(2); if (d) return 0; return x + 1; }",
        &[&[N(3.0), N(5.0)]],
        ANY2,
        [1, 0],
    ),
    // An index below the length of its own array.
    (
        "function f(p, n) { var s = 0; for (var i = 0; i < p.length; i++) s += p[i]; return s; }",
        LIST,
        LISTS,
        [1, 1],
    ),
    (
        "function f(p, n) { for (var i = 0; i < p.length; i++) p[i] = p[i] + n; return p[0]; }",
        LIST,
        LISTS,
        [1, 2],
    ),
    (
        "function f(p, n) { var s = 0, m = p.length; for (var i = n; i < m; i++) s += p[i]; return s; }",
        LIST,
        LISTS,
        [1, 0],
    ),
    (
        "function f(p, n) { if (n >= 0 && n < p.length) return p[n]; return -1; }",
        LIST,
        LISTS,
        [0, 1],
    ),
    (
        "function f(p, n) { if (n < p.length) return p[n]; return -1; }",
        LIST,
        LISTS,
        [0, 0],
    ),
    (
        "function f(p, n) { var s = 0; for (var i = 0; i <= p.length; i++) s += p[i]; return s; }",
        &[&[INTS, N(1.0)], &[HALVES, N(1.0)]],
        LISTS,
        [0, 0],
    ),
    (
        "function f(p, n) { var s = 0; for (var i = 0; i <= p.length; i++) if (i !== n) s += p[i]; return s; }",
        &[&[INTS, N(4.0)]],
        LISTS,
        [0, 0],
    ),
    (
        "function f(p, n) { var s = 0; for (var i = p.length; i > 0; i--) s += p[i - 1]; return s; }",
        LIST,
        LISTS,
        [1, 0],
    ),
    (
        "function f(p, n) { var s = 0; for (var i = 0; i < p.length; i++) { s += p[i]; if (s > 90) { i = i - n; s = 0; } s++; } return s; }",
        LIST,
        LISTS,
        [1, 0],
    ),
    // The length of another array, and an array that changes.
    (
        "function f(p, q, n) { var s = 0; for (var i = 0; i < p.length; i++) s += q[i]; return s; }",
        PAIR,
        PAIRS,
        [1, 1],
    ),
    (
        "function f(p, q, n) { var s = 0; for (var i = 0; i < p.length; i++) { s += p[i]; if (i === n) p = q; } return s; }",
        PAIR,
        PAIRS,
        [1, 1],
    ),
    (
        "function f(p, q, n) { var s = 0; for (var i = 0; i < p.length; i++) { if (i === n) p = q; s += p[i]; } return s; }",
        PAIR,
        PAIRS,
        [1, 0],
    ),
    // A call can make the array shorter: before the element, and after it.
    (
        "function f(p, n) { var s = 0; for (var i = 0; i < p.length; i++) { if (i === n) spoil(p); s = p[i]; } return s; }",
        LIST,
        LISTS,
        [1, 0],
    ),
    (
        "function f(p, n) { var s = 0; for (var i = 0; i < p.length; i++) { s = p[i]; if (i === n) spoil(p); } return s; }",
        LIST,
        LISTS,
        [1, 1],
    ),
    (
        "function f(p, n) { var s = 0, m = p.length; for (var i = 0; i < m; i++) { s = p[i]; if (i === n) spoil(p); } return s; }",
        LIST,
        LISTS,
        [1, 0],
    ),
    (
        "function f(p, n) { var s = 0; for (var i = 0; i < p.length; i++) { for (var j = 0; j < 2; j++) { s = p[i]; if (j + i === n) spoil(p); } } return s; }",
        LIST,
        LISTS,
        [3, 0],
    ),
    // Only bit operations read the sums and the products. The states of the checks below name them, so these
    // checks go back to an earlier state.
    (
        "function f(x, n) { return x + n + 7 & 255; }",
        TWO,
        ANY2,
        [2, 0],
    ),
    (
        "function f(x, n) { var m = x - n; return (m >> 3) + (m & 7) | 0; }",
        TWO,
        ANY2,
        [2, 0],
    ),
    (
        "function f(x, n) { return (x & 0xffff) * (n & 0xffff) + x ^ n; }",
        TWO,
        ANY2,
        [2, 0],
    ),
    // 2^62 is no exact double.
    (
        "function f(x, n) { return x * n + 1 & 255; }",
        TWO,
        ANY2,
        [0, 0],
    ),
    (
        "function f(p, n) { var m = n * 3 + 1, s = p[1]; return (m & 15) + s; }",
        LIST,
        LISTS,
        [2, 0],
    ),
    // A double reads the sum, or it is the result.
    (
        "function f(x, n) { var m = x + n; return (m & 15) + m * 0.5; }",
        TWO,
        ANY2,
        [0, 0],
    ),
    // The step of a store keeps the frame: no state above it does the store again.
    (
        "function f(p, n) { var m = n + 1; p[0] = n; var s = p[1]; return (m & 15) + s; }",
        LIST,
        LISTS,
        [0, 0],
    ),
    (
        "function f(p, n) { var c = 0; for (var i = 0; i < p.length; i++) { var l = p[i] & 255, h = p[i] >> 8, m = n * l + h * 3; l = (m & 15) + p[i] + c; c = (l >> 4) + (m >> 4); p[i] = l & 15; } return c; }",
        LIST,
        LISTS,
        [7, 2],
    ),
];
