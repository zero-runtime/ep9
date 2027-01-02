//! The ways out of the element steps of T2 (`ep9_opt` `build/elem.rs`, `build/view.rs`, `lower/memory.rs`,
//! `lower/view.rs`, `pass/hoist.rs`): each function runs hot with plain arguments, then once with an odd one, then
//! hot again. The log is that of T0: what a call gives or throws, and each array after it.
//!
//! ```text
//!  CASES   name ; text of `f` and its helpers ; arguments of the hot calls ; arguments of the odd calls
//!  run     T0 ; T2 in both forms ; T2 with a collection at each 7th allocation (37th in a debug build)
//! ```
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

use ep9_tier::{Permit, TierFlags, detail_lines, exec_options_for, opt_counts, set_permit};
use ep9_vm::{Dispatch, ExecOptions, Isolate, IsolateConfig, Preset};

const FORCED: TierFlags = TierFlags {
    force: true,
    opt: true,
    ..TierFlags::OFF
};

const WORLD: &str = "
const out = [];
let seen = '';
const text = (v, d = 0) => typeof v === 'number' ? (Object.is(v, -0) ? '-0' : String(v)) : typeof v === 'bigint' ? v + 'n'
  : typeof v !== 'object' || v === null ? typeof v + String(v)
  : d > 1 ? '#' : Object.prototype.toString.call(v).slice(8, -1) + ('length' in v ? v.length : '') + '{' + Object.keys(v).slice(0, 40).map((k) => k + ':' + text(v[k], d + 1)) + '}';
const run = (args) => { let r; try { r = text(f(...args)); } catch (e) { r = '!' + (e instanceof Error ? e.name : text(e)); } out.push(r + ' ' + args.map((a) => text(a))); };
const u8 = (...v) => new Uint8Array(v), f64 = (...v) => new Float64Array(v), i32 = (...v) => new Int32Array(v), u32 = (...v) => new Uint32Array(v), f32 = (...v) => new Float32Array(v);
const detached = (C) => { const v = new C(4); v.buffer.transfer(); return v; };
const tracking = (C) => { const v = new C(new ArrayBuffer(C.BYTES_PER_ELEMENT * 4, { maxByteLength: 64 })); v[1] = 5; return v; };
const shared = (C) => { const v = new C(new SharedArrayBuffer(C.BYTES_PER_ELEMENT * 4)); v[1] = 5; return v; };
const detach = (v) => ({ valueOf() { v.buffer.transfer(); return 3; } });
const cut = (a, n, v) => ({ valueOf() { a.length = n; return v; } });
const holes = (...v) => { const a = v; a.length += 2; return a; };
const long = (...v) => { const a = v; a.length = 1000; return a; };
const sparse = () => { const a = [1, 2, 3]; a[5e6] = 4; return a; };
const proto = (a) => { Object.create(a); return a; };
";

type Case = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
);

/// Each argument list is JS text. An odd call whose text starts with `{` is a block.
const CASES: &[Case] = &[
    (
        "a byte",
        "function f(a, i) { return a[i]; }",
        &["u8(1, 2, 250), 2", "u8(1, 2, 250), 0"],
        &[
            "u8(1, 2), 2", "u8(1, 2), -1", "u8(1, 2), 1.5", "u8(1, 2), 1.0", "u8(1, 2), '1'", "u8(1, 2), 'length'", "u8(1, 2), 1e10", "u8(1, 2), NaN", "u8(1, 2), -0", "u8(), 0",
            "i32(-5, 7), 1", "f32(0.1, 0.2), 1", "new BigInt64Array(3), 1", "new Uint8ClampedArray(3), 1", "[7, 8, 9], 1", "'text', 1", "null, 1", "undefined, 0", "7, 0", "{ 1: 5 }, 1",
            "detached(Uint8Array), 1", "tracking(Uint8Array), 1", "shared(Uint8Array), 1", "new DataView(new ArrayBuffer(8)), 1", "Object.freeze([1, 2]), 1",
        ],
    ),
    (
        "a number of a typed array",
        "function f(a, b, c, d, i) { return a[i] + b[i] * c[i] - d[i]; }",
        &["u32(4294967295, 7), f32(0.1, 3), f64(0.1, NaN), new Int8Array([-1, 2]), 0", "u32(1, 7), f32(-0, 3), f64(0.1, NaN), new Int8Array([-1, 2]), 1"],
        &[
            "u32(1, 7), f32(0.1), f64(0.1, 2), new Int8Array(2), 1", "u32(1, 7), f32(0.1, 2), f64(0.1, 2), new Int8Array(1), 1", "u8(1, 7), f32(0.1, 2), f64(0.1, 2), new Int8Array(3), 1",
            "u32(1, 7), f64(0.1, 2), f64(0.1, 2), new Int8Array(3), 1", "u32(1, 7), f32(0.1, 2), [1, 2], new Int8Array(3), 1", "detached(Uint32Array), f32(0.1, 2), f64(1, 2), new Int8Array(3), 1",
        ],
    ),
    (
        "a store of a byte",
        "function f(a, i, v) { a[i] = v; return v; }",
        &["u8(1, 2, 3), 1, 300", "u8(1, 2, 3), 2, -1", "u8(1, 2, 3), 0, 7.9"],
        &[
            "u8(1, 2, 3), 3, 1", "u8(1, 2, 3), -1, 1", "u8(1, 2, 3), 1, NaN", "u8(1, 2, 3), 1, 1e300", "u8(1, 2, 3), 1, -Infinity", "u8(1, 2, 3), 1, '77'", "u8(1, 2, 3), 1, undefined", "u8(1, 2, 3), 1, null",
            "u8(1, 2, 3), 1, true", "u8(1, 2, 3), 1, 5n", "u8(1, 2, 3), 1, Symbol.iterator", "u8(1, 2, 3), '1', 9", "u8(1, 2, 3), 0.5, 9", "new Uint8ClampedArray(3), 1, 300", "i32(1, 2), 1, 300",
            "[1, 2], 1, 300", "detached(Uint8Array), 1, 3", "tracking(Uint8Array), 1, 3", "shared(Uint8Array), 1, 3", "null, 1, 3",
            "{ const a = u8(1, 2, 3); run([a, 1, detach(a)]); }",
        ],
    ),
    (
        "stores of each type",
        "function f(c, h, i, u, s, d, k, v) { c[k] = v; h[k] = v; i[k] = v; u[k] = v; s[k] = v; d[k] = v; return v; }",
        &[
            "new Uint8ClampedArray(2), new Int16Array(2), i32(0, 0), u32(0, 0), f32(0, 0), f64(0, 0), 1, 2.5",
            "new Uint8ClampedArray(2), new Int16Array(2), i32(0, 0), u32(0, 0), f32(0, 0), f64(0, 0), 0, -3000000000.5",
        ],
        &[
            "new Uint8ClampedArray(2), new Int16Array(2), i32(0, 0), u32(0, 0), f32(0, 0), f64(0, 0), 1, NaN", "new Uint8ClampedArray(2), new Int16Array(2), i32(0, 0), u32(0, 0), f32(0, 0), f64(0, 0), 1, 1e39",
            "new Uint8ClampedArray(2), new Int16Array(2), i32(0, 0), u32(0, 0), f32(0, 0), f64(0, 0), 1, -0", "new Uint8ClampedArray(2), new Int16Array(2), i32(0, 0), u32(0, 0), f32(0, 0), f64(0, 0), 1, 0.5",
            "new Uint8ClampedArray(2), new Int16Array(2), i32(0, 0), u32(0, 0), f32(0, 0), f64(0, 0), 1, 1.5", "new Uint8ClampedArray(2), new Int16Array(2), i32(0, 0), u32(0, 0), f32(0, 0), f64(0, 0), 2, 1.5",
            "new Uint8ClampedArray(2), new Int16Array(2), i32(0, 0), u32(0, 0), f32(0, 0), f64(0, 0), 1, 9e18", "new Uint8ClampedArray(2), new Int16Array(2), i32(0, 0), u32(0, 0), f32(0, 0), f64(0, 0), 1, 7",
            "new Uint8ClampedArray(2), new Int16Array(2), i32(0, 0), detached(Uint32Array), f32(0, 0), f64(0, 0), 1, 7", "new Uint8ClampedArray(2), new Int16Array(2), i32(0, 0), u32(0, 0), f32(0, 0), f64(0, 0), 1, '8'",
        ],
    ),
    (
        "the length of a typed array",
        "function f(a) { let s = 0; for (let i = 0; i < a.length; i++) s += a[i]; return s + a.length; }",
        &["u8(1, 2, 3)", "u8(4)", "u8()"],
        &[
            "f64(0.5, 1.5)", "detached(Uint8Array)", "tracking(Uint8Array)", "shared(Uint8Array)", "[1, 2, 3]", "'abc'", "({ length: 2, 0: 1, 1: 5 })", "null",
            "{ const a = u8(1, 2, 3); Object.defineProperty(a, 'length', { value: 2 }); run([a]); }",
            "{ class V extends Uint8Array { get length() { return 1; } } run([new V(4)]); }",
            "{ const a = u8(1, 2, 3); Object.setPrototypeOf(a, { length: 2 }); run([a]); }",
            "{ Object.defineProperty(Uint8Array.prototype, 'length', { configurable: true, get() { return 2; } }); run([u8(1, 2, 3)]); delete Uint8Array.prototype.length; }",
            "{ const T = Object.getPrototypeOf(Uint8Array.prototype), d = Object.getOwnPropertyDescriptor(T, 'length'); Object.defineProperty(T, 'length', { configurable: true, get() { return 1; } }); run([u8(1, 2, 3)]); Object.defineProperty(T, 'length', d); }",
        ],
    ),
    (
        "a call in the loop takes the bytes away",
        "let k = 0; const g = (a) => { if (++k === 60) a.buffer.transfer(); return 1; };
         function f(a, b) { let s = 0; for (let i = 0; i < a.length; i++) { s += a[i]; s += g(b); } return s; }",
        &["u8(1, 2, 3), u8(1)", "u8(4, 5, 6, 7), u8(1)"],
        &["u8(1, 2, 3), u8(1)", "{ const a = new Uint8Array(200).fill(3); k = 0; run([a, a]); }"],
    ),
    (
        "counts",
        "function f(c, d) { for (let i = 0; i < d.length; i++) c[d[i]]++; return c[0]; }",
        &["u32(1, 2, 4294967295, 0), u8(0, 1, 2, 2)", "u32(0, 0, 0, 0), u8(3, 3)"],
        &["u32(0, 0), u8(0, 1, 2)", "u32(0, 0), i32(0, -1, 1)", "u32(0, 0), f64(0, 0.5, 1)", "{ const a = u8(1, 0, 1, 250); run([a, a]); }", "f32(0, 16777216), u8(1, 1)", "[0, 0.5], u8(0, 1, 1)", "[0, 'a'], u8(0, 1, 1)"],
    ),
    (
        "an element of an array",
        "function f(a, i) { return a[i]; }",
        &["[1, 2, 3], 1", "[1.5, 2, 3], 1", "['a', {}, 3], 1", "[1, 2, 3], 2"],
        &[
            "[1, 2], 2", "[1, 2], -1", "holes(1, 2), 3", "holes(1.5, 2), 2", "long(1, 2), 1", "long(1, 2), 500", "sparse(), 1", "sparse(), 5000000", "[], 0", "new Array(50000000), 7", "[1, 2], '1'", "[1, 2], 0.5",
            "{ const a = [1, 2]; Object.defineProperty(a, 0, { get() { return 'got'; } }); run([a, 0]); }",
            "{ Array.prototype[3] = 'up'; run([holes(1, 2), 3]); delete Array.prototype[3]; }", "'text', 1", "u8(1, 2), 1", "arguments2(), 1",
        ],
    ),
    (
        "a sum of an array",
        "function f(a, n) { let s = 0; for (let i = 0; i < n; i++) s += a[i]; return s; }",
        &["[1, 2, 3], 3", "[4, 5, 6, 7], 4"],
        &["[1, 2], 3", "[1.5, 2], 2", "[1, 'x'], 2", "holes(1, 2), 4", "holes(1, 2), 2", "long(1, 2), 2", "long(1, 2), 5", "[], 0", "[], 1", "sparse(), 3", "[1, 2147483647], 2", "Object.freeze([1, 2]), 2"],
    ),
    (
        "a sum of doubles",
        "function f(a, n) { let s = 0; for (let i = 0; i < n; i++) s += a[i]; return s; }",
        &["[1.5, 2, 3], 3", "[4.5, NaN, 6, -0], 4"],
        &["[1.5, 2], 3", "[1, 2], 2", "[1.5, 'x'], 2", "holes(1.5, 2), 4", "holes(1.5, 2), 2", "long(1.5, 2), 2", "long(1.5, 2), 5", "[], 0", "[], 2", "[1.5, 1e308, 1e308], 3"],
    ),
    (
        "a sum of both forms",
        "function f(a) { let s = 0; for (let i = 0; i < a.length; i++) s += a[i]; return s; }",
        &["[1.5, 2, 3]", "[4, 5, 6]", "[]"],
        &["[1, 'x']", "holes(1.5, 2)", "holes(1, 2)", "[{}, 1]", "long(1, 2.5)", "sparse()", "[undefined]"],
    ),
    (
        "two sides of one array",
        "function f(a, b, k) { for (let i = 0; i < a.length; i++) { a[i] = a[i] * k; b[i] = a[i] + 1; } return a[0]; }",
        &["[1.5, 2.5], [0.5, 1.5], 2", "[3.5, 4.5], [0.5, 1.5], 0.5"],
        &[
            "{ const a = [1.5, 2.5, 3.5]; run([a, a, 2]); }", "[1.5, 2.5], [0.5], 2", "[1.5, 2.5], [1, 2], 2", "[1, 2], [0.5, 1.5], 2", "[1.5, 2.5], ['a', 'b'], 2", "[1.5, 2.5], holes(0.5), 2", "[1.5, 2.5], Object.freeze([0.5, 1.5]), 2",
            "[1.5, 2.5], [0.5, 1.5], 'x'", "[1.5, 2.5], [0.5, 1.5], NaN", "[1.5, 2.5], [0.5, 1.5], undefined", "{ const a = [1.5, 2.5, 3.5]; run([a, [0.5, 1, 1], cut(a, 1, 2)]); }",
        ],
    ),
    (
        "a store that keeps the kind or not",
        "function f(a, i, v) { a[i] = v; return a.length; }",
        &["[1, 2, 3], 1, 7", "[1.5, 2, 3], 1, 7.5", "['a', 2, 3], 1, 'b'"],
        &[
            "[1, 2, 3], 1, 0.5", "[1, 2, 3], 1, 'x'", "[1.5, 2, 3], 1, 'x'", "[1.5, 2, 3], 1, NaN", "[1, 2, 3], 3, 4", "[1, 2, 3], 4, 4", "[1, 2, 3], -1, 4", "[1, 2, 3], 4294967294, 4", "[1, 2, 3], 4294967295, 4", "holes(1, 2), 3, 4",
            "Object.freeze([1, 2, 3]), 1, 7", "Object.seal([1, 2, 3]), 1, 7", "Object.seal([1, 2, 3]), 3, 7", "Object.preventExtensions([1, 2, 3]), 3, 7", "sparse(), 1, 7", "long(1, 2), 400, 7", "new Array(60000000), 9, 1",
        ],
    ),
    (
        "an array that grows",
        "function f(a, n, v) { for (let i = 0; i < n; i++) a[a.length] = v; return a.length; }",
        &["[1, 2], 9, 3", "[1.5], 9, 2.5", "['a'], 5, 'b'", "[], 20, 1"],
        &[
            "[1, 2], 3, 0.5", "[1, 2], 3, 'x'", "[1.5], 3, 'x'", "[1.5], 3, NaN", "holes(1, 2), 3, 4", "holes(1.5), 3, 4", "Object.freeze([1]), 2, 1", "Object.seal([1]), 2, 1", "Object.preventExtensions([1]), 2, 1", "sparse(), 2, 9",
            "{ const a = [1]; Object.defineProperty(a, 'length', { writable: false }); run([a, 2, 1]); }", "{ const a = [1]; a.length = 4294967295; run([a, 1, 1]); }", "{ const a = proto([1, 2]); run([a, 3, 4]); }",
            "{ const a = [1, 2]; Object.setPrototypeOf(a, { set 2(v) { seen += 'set ' + v; } }); run([a, 2, 4]); }",
            "{ Object.defineProperty(Array.prototype, 2, { configurable: true, set(v) { seen += 'up ' + v; } }); run([[1, 2], 2, 4]); delete Array.prototype[2]; run([[1, 2], 2, 4]); }",
        ],
    ),
    (
        "an array that gets its elements",
        "function f(n, k, at) { const a = new Array(n); for (let i = 0; i < n; i++) a[i + at] = i * k; return a; }",
        &["9, 1, 0", "20, 0.5, 0", "7, 3, 0"],
        &["9, 1, 1", "9, 1, 3", "9, 'x', 0", "9, 1, -1", "9, 1, 1073741820", "9, 1, 2147483640", "0, 1, 0", "9, 1, 0.5", "9, 1n, 0", "9, Infinity, 0"],
    ),
    (
        "rows",
        "function f(a, b, n) { let s = 0; for (let i = 0; i < n; i++) s += a[i] * b[i][1]; return s; }",
        &["[1.5, 2, 3], [[1, 2.5], [3, 4.5], [5, 6.5]], 3", "[1, 2.5, 3], [[1, 2.5], [3, 4.5], [5, 6.5]], 3"],
        &["[1.5, 2, 3], [[1, 2.5], [3], [5, 6.5]], 3", "[1.5, 2, 3], [[1, 2.5], null, [5, 6.5]], 3", "[1.5, 2, 3], [[1, 2.5], [1, 2], [5, 6.5]], 3", "[1.5, 2, 3], [[1, 2.5], f64(1, 2), [5, 6.5]], 3", "[1.5, 2, 3], [[1, 2.5], holes(1.5), 7], 3", "[1.5, 2, 3], [[1, 2.5], 'ab', { 1: 4 }], 3"],
    ),
    (
        "products and quotients of int32",
        "function f(a, b, k) { let s = 0; for (let i = 0; i < a.length; i++) { const p = a[i] * b[i]; s = (s + (p + i) * 3) | 0; if (p / 4 === k) s += 1000; } return s; }",
        &["[4, 8, 12], [1, 2, 3], 4", "[8, 16], [1, 1], 1"],
        &["[0, 8], [-1, 1], 0", "[-4, 0], [1, 0], -1", "[65536, 4], [65536, 1], 1", "[5, 8], [1, 1], 2", "[-8, 4], [1, 1], -2", "[1.5, 4], [1, 1], 1", "['4', 4], [1, 1], 1"],
    ),
    (
        "elements in bodies",
        "function get(v, i) { return i < v.length ? v[i] : -1; } function put(v, i, x) { v[i] = x; return v[i]; }
         function f(a, b, n) { let s = 0; for (let i = 0; i < n; i++) { s += get(a, i); s += put(b, i, s & 7); } return s; }",
        &["u8(1, 2, 3), f64(1, 2, 3), 3", "u8(4, 5, 6, 7), f64(1, 2, 3, 4), 4"],
        &[
            "u8(1, 2), f64(1, 2, 3), 3", "u8(1, 2, 3), f64(1, 2), 3", "f64(0.5, 1.5), f64(1, 2), 2", "u8(1, 2), u8(1, 2), 2", "[1, 2], f64(1, 2), 2", "u8(1, 2), [1, 2], 2", "detached(Uint8Array), f64(1, 2), 2", "u8(1, 2), detached(Float64Array), 2",
            "tracking(Uint8Array), f64(1, 2), 2", "null, f64(1, 2), 2", "u8(1, 2), null, 2", "u8(1, 2), f64(1, 2), 1.5", "{ const a = f64(1, 2, 3); run([a, a, 3]); }",
            "{ Object.defineProperty(Uint8Array.prototype, 'length', { configurable: true, get() { return 1; } }); run([u8(1, 2, 3), f64(1, 2, 3), 3]); delete Uint8Array.prototype.length; }",
        ],
    ),
    (
        "elements in a constructor",
        "class P { constructor(v, i, a) { this.x = v[i]; this.y = a[i] * 0.5; this.v = v; } sum(k) { return this.x - this.y + this.v[k]; } }
         function f(v, a, n) { let s = 0; for (let i = 0; i < n; i++) { const p = new P(v, i, a); s += p.sum(i); } return s; }",
        &["u8(1, 2, 3), [1, 2, 3], 3", "u8(4, 5, 6, 7), [1, 2, 3, 4], 4"],
        &[
            "u8(1, 2), [1, 2, 3], 3", "u8(1, 2, 3), [1, 2], 3", "f64(0.5, 1.5), [1, 2], 2", "u8(1, 2), [1.5, 2], 2", "u8(1, 2), [1, 'x'], 2", "u8(1, 2), [1, { valueOf() { seen += 'v'; return 4; } }], 2", "[1, 2], u8(1, 2), 2", "detached(Uint8Array), [1, 2], 2",
            "u8(1, 2, 3), holes(1, 2), 4", "null, [1, 2], 2", "u8(1, 2), null, 2",
        ],
    ),
    (
        "stores of elements and of fields in a body",
        "class Q { constructor() { this.a = []; this.n = 0; this.last = null; } add(x) { const a = this.a, n = this.n; a[n] = x; this.n = n + 1; this.last = x; return a.length; } }
         function f(x, y, n) { const q = new Q(); let s = 0; for (let i = 0; i < n; i++) { s += q.add(x); q.a[i] = y; s += q.n; } return s + text(q); }",
        &["1, 2, 9", "3, 4, 5"],
        &["1.5, 2, 5", "1, 'x', 5", "'x', 2, 5", "{}, 2, 5", "1, undefined, 5", "1, 2, 20", "NaN, 1, 3", "-0, 1, 3", "2147483647, 1, 3"],
    ),
    (
        "the bytes of an array that no one names",
        "class R { constructor(z) { this.z = z; this.y = 0; } }
         const take = (o, i) => { const a = o.buf; a[i] = 5; o.buf = null; const z = o.buf, p = new R(z); p.y = a[i] + a[i + 1]; return p; };
         function f(n, k, C) { let s = 0; for (let i = 0; i < n; i++) { const o = { buf: new C(64).fill(3) }; s += take(o, k).y; } return s; }",
        &["9, 1, Uint8Array", "7, 2, Uint8Array"],
        &["9, 63, Uint8Array", "9, 64, Uint8Array", "9, 1, Float64Array", "9, 1, Array", "3, 1.5, Uint8Array", "9, 1, null"],
    ),
];

fn run(flags: TierFlags, dispatch: Dispatch, src: &str, stress: u32) -> Result<String, String> {
    let exec = match flags.on() {
        false => ExecOptions::jit(),
        true => exec_options_for(Preset::JIT, flags, dispatch).expect("T2 in this build"),
    };
    let mut config = IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    config.heap.gc_stress = stress;
    config.heap.verify_after_gc = stress != 0;
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .unwrap_or_else(|e| panic!("{e:?}\n{src}"));
    let out = iso.with_cx(|cx| {
        let v = cx.run_script(unit, "elems.js")?;
        Ok(cx.display(v))
    });
    out.map_err(|e| e.message)
}

/// `f` hot, one odd call (or all of them, one after the other), and `f` hot again.
fn script(f: &str, train: &[&str], odd: &[&str]) -> String {
    let call = |args: &&str| match args.starts_with('{') && args.ends_with('}') {
        true => (*args).to_owned(),
        false => format!("run([{args}]);"),
    };
    let train: String = train.iter().map(call).collect();
    let odd: String = odd.iter().map(call).collect();
    format!(
        "{WORLD}{f}\nfunction arguments2() {{ return (function () {{ return arguments; }})(1, 2); }}
         for (let r = 0; r < 12; r++) {{ {train} }} out.length = 0;
         {odd}
         for (let r = 0; r < 4; r++) {{ {train} }} {odd} {train}
         out.join('\\n') + seen;"
    )
}

/// `all`: in both forms and with many collections; else in one form.
fn check(name: &str, src: &str, all: bool) {
    let want = run(TierFlags::OFF, Dispatch::Sibling, src, 0);
    assert!(want.is_ok(), "{name}: {want:?}\n{src}");
    let stress = if cfg!(debug_assertions) { 37 } else { 7 };
    let arms = [
        (Dispatch::Sibling, 0),
        (Dispatch::Match, 0),
        (Dispatch::Sibling, stress),
    ];
    for &(dispatch, stress) in &arms[..if all { 3 } else { 1 }] {
        let got = run(FORCED, dispatch, src, stress);
        assert_eq!(got, want, "{name}, {dispatch:?}, stress {stress}\n{src}");
    }
}

/// `body` on a large native stack: with no optimization each instruction that T0 runs takes some of it.
fn on_a_large_stack(body: impl FnOnce() + Send + 'static) {
    let _ = set_permit(Permit::BUILD);
    let thread = std::thread::Builder::new().stack_size(4 << 30);
    if let Err(p) = thread.spawn(body).expect("a thread").join() {
        std::panic::resume_unwind(p);
    }
}

#[test]
fn each_way_out_gives_what_t0_gives() {
    on_a_large_stack(|| {
        for (name, f, train, odd) in CASES {
            let before = opt_counts();
            for one in *odd {
                // A debug build takes 2 minutes for all arms of each call.
                let all = !cfg!(debug_assertions);
                check(&format!("{name}: {one}"), &script(f, train, &[*one]), all);
            }
            check(name, &script(f, train, odd), true);
            let after = opt_counts();
            assert!(after.0 > before.0, "{name}: no T2 code");
            assert!(after.1 > before.1, "{name}: no exit, {:#?}", detail_lines());
        }
    });
}
