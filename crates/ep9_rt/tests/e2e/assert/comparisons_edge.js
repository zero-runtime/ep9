// Deep comparison edge cases: getters, Proxy traps & order, cycles, two-pass Map/Set object keys,
// -0/NaN, TypedArrays (incl. Float16/32/64 loose vs strict, detached, DataView), boxed primitives,
// Errors with cause/errors, symbols, sparse arrays, private fields, WeakMap/WeakSet/Promise,
// URL, cross-realm (node:vm), subclassed collections.
// node: 24.22.1
// stress-every: 60
'use strict';

const assert = require('node:assert');
const util = require('node:util');
const vm = require('node:vm');

const eq = (label, a, b) => {
  const s = util.isDeepStrictEqual(a, b);
  let l;
  try { assert.deepEqual(a, b); l = true; } catch (e) { l = e.code === 'ERR_ASSERTION' ? false : e.code; }
  let p;
  try { assert.partialDeepStrictEqual(a, b); p = true; } catch (e) { p = e.code === 'ERR_ASSERTION' ? false : e.code; }
  console.log(label, s, l, p);
};

// 1. Getters: own, inherited, throwing, and mid-comparison mutation!
{
  const a = { get x() { return 1; }, y: 2 };
  const b = { x: 1, y: 2 };
  eq('getter_plain', a, b);

  const mutA = { get a() { mutB.b = 99; return 1; }, b: 2 };
  const mutB = { a: 1, b: 2 };
  eq('getter_mutates_sibling', mutA, mutB);

  const mutA2 = { a: { get v() { mutB2.b = 99; return 1; } }, b: 2 };
  const mutB2 = { a: { v: 1 }, b: 2 };
  eq('nested_getter_mutates_outer', mutA2, mutB2);

  const thrower = { get x() { throw new RangeError('boom'); } };
  try { util.isDeepStrictEqual(thrower, { x: 1 }); console.log('getter_throw: none'); }
  catch (e) { console.log('getter_throw:', e.name, e.message); }
}

// 2. Proxy trap order
{
  function traceProxy(target, tag, log) {
    return new Proxy(target, {
      get(t, k, r) { log.push(`${tag}:get:${String(k)}`); return Reflect.get(t, k, r); },
      getOwnPropertyDescriptor(t, k) { log.push(`${tag}:gopd:${String(k)}`); return Reflect.getOwnPropertyDescriptor(t, k); },
      ownKeys(t) { log.push(`${tag}:ownKeys`); return Reflect.ownKeys(t); },
      getPrototypeOf(t) { log.push(`${tag}:gpo`); return Reflect.getPrototypeOf(t); },
    });
  }
  const log1 = [];
  const r1 = util.isDeepStrictEqual(traceProxy({ a: 1, b: 2 }, 'A', log1), traceProxy({ a: 1, b: 2 }, 'B', log1));
  console.log('proxy_obj', r1, log1.join(','));

  const log2 = [];
  const r2 = util.isDeepStrictEqual(traceProxy([1, 2], 'A', log2), traceProxy([1, 2], 'B', log2));
  console.log('proxy_arr', r2, log2.join(','));

  const log3 = [];
  const r3 = util.isDeepStrictEqual(traceProxy({ b: 2, a: 1 }, 'A', log3), traceProxy({ a: 1, b: 2 }, 'B', log3));
  console.log('proxy_unordered', r3, log3.join(','));
}

// 3. Cycles at depths 1, 2, 3, 4, arrays, Maps, Sets, asymmetric
{
  const c1 = { v: 1 }; c1.self = c1;
  const c2 = { v: 1 }; c2.self = c2;
  const c3 = { v: 1 }; c3.self = { v: 1, self: c3 };
  eq('cycle_1', c1, c2);
  eq('cycle_asym', c1, c3);

  // Depth 4 chain with cycle
  const makeChain = (leaf) => {
    const d = { v: leaf };
    const c = { d };
    const b = { c };
    const a = { b };
    d.back = a;
    return a;
  };
  eq('cycle_depth4_eq', makeChain(1), makeChain(1));
  eq('cycle_depth4_neq', makeChain(1), makeChain(2));

  const arr1 = [1]; arr1.push(arr1);
  const arr2 = [1]; arr2.push(arr2);
  eq('cycle_arr', arr1, arr2);

  const m1 = new Map(); m1.set(m1, m1);
  const m2 = new Map(); m2.set(m2, m2);
  eq('cycle_map', m1, m2);

  const s1 = new Set(); s1.add(s1);
  const s2 = new Set(); s2.add(s2);
  eq('cycle_set', s1, s2);
}

// 4. Two-pass Map & Set with objects, mixed primitives, null/undefined, -0/NaN, subclasses
{
  eq('set_2obj_eq', new Set([{ a: 1 }, { b: 2 }]), new Set([{ b: 2 }, { a: 1 }]));
  eq('set_2obj_neq', new Set([{ a: 1 }, { b: 2 }]), new Set([{ a: 1 }, { b: 3 }]));
  eq('set_5obj_rev', new Set([0, 1, 2, 3, 4].map((i) => ({ i }))), new Set([4, 2, 0, 3, 1].map((i) => ({ i }))));
  eq('set_mixed_null', new Set([null, { a: 1 }, 1, undefined]), new Set([undefined, 1, { a: 1 }, null]));
  eq('set_loose_prim', new Set([1, '2', null, { a: 1 }]), new Set(['1', 2, undefined, { a: '1' }]));
  eq('set_partial_obj', new Set([{ a: 1, b: 2 }, { c: 3 }, { d: 4 }]), new Set([{ c: 3 }, { a: 1 }]));
  eq('set_nan_zero', new Set([NaN, -0]), new Set([NaN, +0]));

  eq('map_1obj_eq', new Map([[{ a: 1 }, { b: 2 }]]), new Map([[{ a: 1 }, { b: 2 }]]));
  eq('map_5obj_rev', new Map([0, 1, 2, 3, 4].map((i) => [{ i }, i * 10])), new Map([3, 1, 4, 0, 2].map((i) => [{ i }, i * 10])));
  eq('map_5obj_val_diff', new Map([0, 1, 2, 3, 4].map((i) => [{ i }, i])), new Map([0, 1, 2, 3, 4].map((i) => [{ i }, i === 2 ? 99 : i])));
  eq('map_mixed_null', new Map([[null, 1], [{ a: 1 }, 2], ['k', 3]]), new Map([['k', 3], [null, 1], [{ a: 1 }, 2]]));
  eq('map_loose_prim', new Map([[1, 'a'], [null, 2], [{ k: 1 }, 3]]), new Map([['1', 'a'], [undefined, '2'], [{ k: '1' }, '3']]));
  eq('map_partial_obj', new Map([[{ a: 1, b: 2 }, { x: 1, y: 2 }], ['k', 9]]), new Map([[{ a: 1 }, { x: 1 }]]));

  // Subclassed Set & Map with custom methods
  let customHasCalls = 0;
  class MySet extends Set {
    has(v) { customHasCalls++; return super.has(v); }
  }
  const ms1 = new MySet([1, { a: 1 }]);
  const ms2 = new MySet([1, { a: 1 }]);
  console.log('sub_set', util.isDeepStrictEqual(ms1, ms2), customHasCalls > 0);

  let customGetCalls = 0;
  class MyMap extends Map {
    get(k) { customGetCalls++; return super.get(k); }
  }
  const mm1 = new MyMap([['a', 1], [{ b: 2 }, 3]]);
  const mm2 = new MyMap([['a', 1], [{ b: 2 }, 3]]);
  console.log('sub_map', util.isDeepStrictEqual(mm1, mm2), customGetCalls > 0);
}

// 5. -0, NaN, BigInt, TypedArrays, DataView, ArrayBuffer, detached
{
  eq('zero_negzero', 0, -0);
  eq('nan_nan', NaN, NaN);
  eq('bigint_num', 1n, 1);
  eq('bigint_str', 1n, '1');
  eq('fn_str', function f() {}, 'function f() {}');

  eq('u8_eq', new Uint8Array([1, 2, 3]), new Uint8Array([1, 2, 3]));
  eq('u8_sub', new Uint8Array([1, 2, 3, 4]), new Uint8Array([2, 4]));
  eq('u8_extra_key', Object.assign(new Uint8Array([1]), { a: 1 }), new Uint8Array([1]));
  eq('f32_negzero', new Float32Array([-0]), new Float32Array([0]));
  eq('f32_nan', new Float32Array([NaN]), new Float32Array([NaN]));
  eq('f64_negzero', new Float64Array([-0]), new Float64Array([0]));
  eq('f64_nan', new Float64Array([NaN]), new Float64Array([NaN]));
  if (typeof Float16Array === 'function') {
    eq('f16_negzero', new Float16Array([-0]), new Float16Array([0]));
    eq('f16_nan', new Float16Array([NaN]), new Float16Array([NaN]));
  }
  eq('dv_eq', new DataView(new Uint8Array([1, 2, 3, 4]).buffer, 1, 2), new DataView(new Uint8Array([9, 2, 3, 8]).buffer, 1, 2));
  eq('dv_vs_obj', new DataView(new ArrayBuffer(2)), { byteLength: 2 });
  eq('ab_eq', new Uint8Array([1, 2, 3]).buffer, new Uint8Array([1, 2, 3]).buffer);
  eq('ab_partial', new Uint8Array([1, 2, 3, 4]).buffer, new Uint8Array([2, 4]).buffer);
  eq('sab_eq', new SharedArrayBuffer(4), new SharedArrayBuffer(4));

  // Detached ArrayBuffer & view
  const ab1 = new ArrayBuffer(4);
  const v1 = new Uint8Array(ab1);
  ab1.transfer();
  const ab2 = new ArrayBuffer(0);
  const v2 = new Uint8Array(ab2);
  try { util.isDeepStrictEqual(ab1, ab2); console.log('detached_ab: ok'); }
  catch (e) { console.log('detached_ab:', e.name); }
  eq('detached_view', v1, v2);
}

// 6. Boxed primitives
{
  eq('box_num_eq', new Number(1), new Number(1));
  eq('box_num_zero', new Number(-0), new Number(0));
  eq('box_num_nan', new Number(NaN), new Number(NaN));
  eq('box_str', new String('abc'), new String('abc'));
  eq('box_bool', new Boolean(true), new Boolean(false));
  eq('box_bigint', Object(1n), Object(1n));
  const sym = Symbol('s');
  eq('box_sym_same', Object(sym), Object(sym));
  eq('box_sym_diff', Object(Symbol('s')), Object(Symbol('s')));
}

// 7. Errors with cause and errors
{
  eq('err_same', new Error('m'), new Error('m'));
  eq('err_cause_eq', new Error('m', { cause: { a: 1 } }), new Error('m', { cause: { a: 1 } }));
  eq('err_cause_undef_vs_absent', new Error('m', { cause: undefined }), new Error('m'));
  eq('err_agg_eq', new AggregateError([new Error('a')], 'm'), new AggregateError([new Error('a')], 'm'));
  eq('err_agg_neq', new AggregateError([new Error('a')], 'm'), new AggregateError([new Error('b')], 'm'));
  eq('err_partial_empty_msg', new Error('actual msg'), new Error(''));
}

// 8. Symbols, sparse arrays, loose array quirks, private fields, null proto, WeakMap/Promise, URL
{
  const s = Symbol('k');
  const ns = Symbol('nonenum');
  const o1 = { [s]: 1 };
  const o2 = { [s]: 2 };
  Object.defineProperty(o1, ns, { value: 1, enumerable: false });
  Object.defineProperty(o2, ns, { value: 2, enumerable: false });
  eq('sym_enum_diff', o1, o2);
  eq('sym_nonenum_only', Object.defineProperty({}, ns, { value: 1 }), Object.defineProperty({}, ns, { value: 2 }));

  eq('sparse_vs_undef', [1, , 3], [1, undefined, 3]);
  eq('sparse_vs_sparse', [1, , 3], [1, , 3]);
  eq('loose_arr_1_null', [1], [null]);
  eq('loose_arr_hole_null', [,], [null]);
  eq('loose_arr_null_1', [null], [1]);
  eq('loose_arr_null_hole', [null], [,]);
  eq('partial_sparse', [1, , 2, , 3], [1, , 3]);

  class WithPriv {
    #secret;
    constructor(v, pub) { this.#secret = v; this.pub = pub; }
  }
  eq('priv_class', new WithPriv(1, 'a'), new WithPriv(2, 'a'));

  eq('null_proto_ctor_obj', Object.assign(Object.create(null), { constructor: Object }), { constructor: Object });
  eq('null_proto_vs_plain', Object.create(null), {});

  eq('weakmap_diff', new WeakMap(), new WeakMap());
  eq('weakset_diff', new WeakSet(), new WeakSet());
  eq('promise_diff', Promise.resolve(1), Promise.resolve(1));
  const p = Promise.resolve(1);
  eq('promise_same', p, p);

  eq('url_eq', new URL('https://example.com/a?x=1'), new URL('https://example.com/a?x=1'));
  eq('url_neq', new URL('https://example.com/a'), new URL('https://example.com/b'));
}

// 9. Cross-realm (node:vm)
{
  const r = vm.runInNewContext(`({
    obj: { a: 1, b: [2, 3] },
    arr: [1, 2, 3],
    date: new Date(12345),
    re: /abc/gi,
    err: new TypeError('boom'),
    map: new Map([['k', { v: 1 }]]),
    set: new Set([{ v: 1 }, 2]),
    u8: new Uint8Array([1, 2, 3]),
    ab: new Uint8Array([4, 5]).buffer,
    boxNum: new Number(7),
  })`);
  eq('vm_obj', r.obj, { a: 1, b: [2, 3] });
  eq('vm_arr', r.arr, [1, 2, 3]);
  eq('vm_date', r.date, new Date(12345));
  eq('vm_re', r.re, /abc/gi);
  eq('vm_err', r.err, new TypeError('boom'));
  eq('vm_map', r.map, new Map([['k', { v: 1 }]]));
  eq('vm_set', r.set, new Set([{ v: 1 }, 2]));
  eq('vm_u8', r.u8, new Uint8Array([1, 2, 3]));
  eq('vm_ab', r.ab, new Uint8Array([4, 5]).buffer);
  eq('vm_box', r.boxNum, new Number(7));
}
