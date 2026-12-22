// Elements at sites that see 1 kind of array and many: TypedArrays (the T0 body in each tier) and
// Arrays at a store site with many shapes (a shared routine of T1; `t1_shared.rs` of ep9_cli runs
// this program too).
let out = '';
const box = { valueOf() { out += 'conv '; return 5; } };
const TYPES = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array];
const VALUES = [0, 1, -1, 127, 128, 255, 256, -129, 32768, 65535, 65536, 2147483647, -2147483648, 0.5, -0.5, 1.5, 254.5, 255.5, -0, NaN, Infinity, -Infinity, 4294967295, 1e10, 16777217, 1e-46, '7', 'x', null, undefined, true, box];
const KEYS = [0, 1, 7, 8, -1, 2147483647, -2147483648, 0.5, -0, NaN, '1', '-0', '1.5', 'length', 'x', null];
function show(v) { return Object.is(v, -0) ? '-0' : typeof v === 'bigint' ? v + 'n' : String(v); }
function attempt(f, ...a) { try { return show(f(...a)); } catch (e) { return e.name; } }

// 1 type per site. The function text is per type, so each one has its own feedback.
for (const T of TYPES) {
  const get = new Function('a', 'i', 'return a[i] /* ' + T.name + ' */'), set = new Function('a', 'i', 'v', 'a[i] = v; return a[i] /* ' + T.name + ' */');
  const a = new T(8); for (let k = 0; k < 4; k++) for (let i = 0; i < 8; i++) set(a, i, k + i);
  let r = ''; for (let k = 0; k < 3; k++) for (let i = 0; i < 8; i++) r += attempt(get, a, i) + ' ';
  r += '| '; for (const v of VALUES) r += attempt(set, a, 3, v) + ' '; r += '| ' + a.join() + ' | ';
  for (const k of KEYS) r += attempt(set, a, k, 9) + ' ' + attempt(get, a, k) + ' ';
  out += T.name + ' ' + r + Object.keys(a).length + '\n';
}
// All types at 1 site, then other receivers.
{
  const get = (a, i) => a[i], set = (a, i, v) => { a[i] = v; };
  for (let k = 0; k < 3; k++) for (const T of TYPES) { const a = new T([1, 2, 3.7, 4]); set(a, 1, -2); set(a, 2, 300.5); out += [get(a, 0), get(a, 1), get(a, 2), get(a, 4)].map(show).join() + ' '; }
  for (const T of [BigInt64Array, BigUint64Array]) for (let k = 0; k < 3; k++) { const a = new T(2); out += attempt(set, a, 0, 5n) + attempt(set, a, 1, -5n) + attempt(set, a, 0, 5) + [get(a, 0), get(a, 1), get(a, 2)].map(show).join() + ' '; }
  for (const o of [[1, 2, 3], [1.5, 2.5], ['a', 'b'], { 0: 'zero', 1: 'one' }, 'text', new DataView(new ArrayBuffer(4)), new ArrayBuffer(4), 5, null]) out += attempt(set, o, 1, 7) + ' ' + attempt(get, o, 1) + ' '; out += '\n';
}
// Views that share a buffer, with an offset; -0, NaN and big values through the bytes.
{
  const buf = new ArrayBuffer(32), f64 = new Float64Array(buf, 8, 2), f32 = new Float32Array(buf, 8, 4), u32 = new Uint32Array(buf, 8), i32 = new Int32Array(buf, 8), u8 = new Uint8Array(buf), u16 = new Uint16Array(buf, 10, 3);
  const f = (v) => { f64[0] = v; const r = [u32[0], u32[1], i32[1], u8[15], u16[2], f32[1]]; f32[0] = v; r.push(i32[0], f32[0]); return r.map(show).join(); };
  for (let i = 0; i < 4; i++) f(i); for (const v of [0, -0, 1, 1.5, NaN, Infinity, 1e300, 0.1, -2147483648]) out += f(v) + ' '; out += '\n';
  const nan = (x) => { u32[0] = x; u32[1] = 0xfff80000; const v = f64[0]; f64[1] = v; return [v !== v, u32[3] >>> 19 & 0xfff, typeof v].join(); }; for (const x of [0, 1, 5, 4294967295]) out += nan(x) + ' '; out += '\n';
  const raw = (x) => { u32[0] = x; const v = f32[0]; return show(v) + (v === v); }; for (const x of [0x7fc00001, 0xffc00000, 0x7f800000, 0x80000000, 1, 0x3f800000]) out += raw(x) + ' '; out += '\n';
}
// Buffers that are detached, that change their length, that are shared; subarrays.
{
  const get = (a, i) => a[i], set = (a, i, v) => { a[i] = v; return a.length; };
  const a = new Uint8Array(8); for (let i = 0; i < 8; i++) set(a, i, i + 1); out += [get(a, 7), get(a, 8)].map(show).join() + ' ';
  const moved = a.buffer.transfer(); out += [get(a, 0), set(a, 0, 5), get(a, 0), get(new Uint8Array(moved), 7)].map(show).join() + ' ';
  const rab = new ArrayBuffer(4, { maxByteLength: 16 }), track = new Uint8Array(rab), fixed = new Uint8Array(rab, 1, 2);
  for (let k = 0; k < 3; k++) { set(track, 3, k + 1); set(fixed, 1, k + 5); out += [get(track, 3), get(track, 2), get(fixed, 1), get(fixed, 2)].map(show).join() + ' '; }
  rab.resize(8); set(track, 7, 9); out += [get(track, 7), get(track, 8), get(fixed, 1)].map(show).join() + ' '; rab.resize(2); out += [get(track, 3), get(fixed, 0), get(fixed, 1), set(fixed, 0, 1)].map(show).join() + ' '; rab.resize(16); out += [get(track, 3), get(fixed, 0), get(fixed, 1)].map(show).join() + '\n';
  const shared = new Uint8Array(new SharedArrayBuffer(4)), sub = new Int16Array([1, 2, 3, 4]).subarray(1, 3); for (let k = 0; k < 3; k++) { set(shared, 1, k + 300); set(sub, 1, k - 70000); out += [get(shared, 1), get(shared, 4), get(sub, 0), get(sub, 1), get(sub, 2)].map(show).join() + ' '; } out += '\n';
  const empty = new Float64Array(0); for (let k = 0; k < 3; k++) out += [get(empty, 0), set(empty, 0, 1), get(empty, -1)].map(show).join() + ' '; out += '\n';
}
// Arrays at a store site with many shapes: each elements kind, holes, the end, a frozen Array.
{
  const set = (a, i, v) => { a[i] = v; }, s = (a, i, v) => { 'use strict'; a[i] = v; };
  const make = [() => [1, 2, 3], () => [1.5, 2, 3], () => ['a', 'b', 'c'], () => [1, , 3], () => [1.5, , 3], () => ['a', , 'c'], () => Object.assign([1, 2, 3], { p: 1 }), () => Object.freeze([1, 2, 3]), () => Object.seal([1, 2, 3]), () => [], () => { const a = [1, 2, 3]; Object.defineProperty(a, 1, { value: 2, writable: false }); return a; }];
  for (const m of make) for (const v of [1, 0.5, 'x', null, { id: 1 }, -0, NaN, undefined]) { const a = m(); set(a, 1, v); const r = attempt(s, a, 0, v); set(a, a.length, v); out += a.map((e) => typeof e === 'object' && e ? 'o' : show(e)).join() + (r === 'undefined' ? '' : r) + a.length + ' '; } out += '\n';
  const old = [[{}, {}], [1, 2], [0.5, 1.5], ['a', 'b'], Object.assign([{}, {}], { p: 1 })]; gc(); for (let i = 0; i < 12; i++) { for (const a of old) set(a, i & 1, i % 5 === 4 ? 's' + i : { id: i }); if (i % 3 === 0) gc(); } out += old.map((a) => a.map((e) => e.id ?? e).join()).join(' ') + '\n';
}
print(out.trimEnd());
