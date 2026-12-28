// Tests for all known implementation fault classes + exact surface descriptors of
// node:assert, node:assert/strict, Assert, and AssertionError.
// node: 24.22.1
// stress-every: 40
'use strict';

const assert = require('node:assert');
const strictAssert = require('node:assert/strict');
const util = require('node:util');

// Fault 1: Prototype methods replaced after load (Set.prototype.has, Map.prototype.get,
// SetIteratorPrototype.next, Object.prototype.constructor, Object.prototype[Symbol.toStringTag],
// RegExp.prototype.exec). Always restore before printing!
{
  const results = [];

  // 1a. Set.prototype.has replaced (Node calls live a.has)
  const origSetHas = Set.prototype.has;
  let setHasCalled = 0;
  try {
    Set.prototype.has = function (v) { setHasCalled++; return origSetHas.call(this, v); };
    const eq = util.isDeepStrictEqual(new Set([1, 2]), new Set([1, 2]));
    results.push(['set_has', eq, setHasCalled > 0]);
  } finally {
    Set.prototype.has = origSetHas;
  }

  // 1b. Map.prototype.get replaced (Node calls live a.get)
  const origMapGet = Map.prototype.get;
  let mapGetCalled = 0;
  try {
    Map.prototype.get = function (k) { mapGetCalled++; return origMapGet.call(this, k); };
    const eq = util.isDeepStrictEqual(new Map([['a', 1]]), new Map([['a', 1]]));
    results.push(['map_get', eq, mapGetCalled > 0]);
  } finally {
    Map.prototype.get = origMapGet;
  }

  // 1c. SetIteratorPrototype.next replaced
  const setIterProto = Object.getPrototypeOf(new Set().values());
  const origIterNext = setIterProto.next;
  let iterNextCalled = 0;
  try {
    setIterProto.next = function () { iterNextCalled++; return origIterNext.call(this); };
    const eq = util.isDeepStrictEqual(new Set([1]), new Set([1]));
    results.push(['set_iter_next', eq, iterNextCalled > 0]);
  } finally {
    setIterProto.next = origIterNext;
  }

  // 1d. Object.prototype.constructor replaced (value write without shape change!)
  const origObjCtor = Object.prototype.constructor;
  try {
    Object.prototype.constructor = function Fake() {};
    const eq = util.isDeepStrictEqual({ a: 1 }, Object.assign(Object.create(null), { a: 1 }));
    results.push(['obj_proto_ctor', eq]);
  } finally {
    Object.prototype.constructor = origObjCtor;
  }

  // 1e. Object.prototype[Symbol.toStringTag] added
  try {
    Object.prototype[Symbol.toStringTag] = 'CustomTag';
    const eq = util.isDeepStrictEqual({ a: 1 }, { a: 1 });
    const neq = util.isDeepStrictEqual({ a: 1 }, { a: 1, [Symbol.toStringTag]: 'Other' });
    results.push(['obj_proto_tag', eq, neq]);
  } finally {
    delete Object.prototype[Symbol.toStringTag];
  }

  // 1f. RegExp.prototype.exec replaced (Node uses primordial RegExpPrototypeExec in match/throws!)
  const origExec = RegExp.prototype.exec;
  let execCalls = 0;
  try {
    RegExp.prototype.exec = function () { execCalls++; return null; };
    assert.match('abc', /b/);
    assert.throws(() => { throw new Error('abc'); }, /b/);
    results.push(['re_exec_primordial', execCalls === 0]);
  } finally {
    RegExp.prototype.exec = origExec;
  }

  for (const r of results) console.log('fault1', ...r);
}

// Fault 2: Exact property read order in new AssertionError(options) and new Assert(options)
{
  const order = [];
  const opts = {};
  for (const [k, v] of [
    ['message', 'm'], ['operator', '=='], ['stackStartFn', undefined],
    ['details', undefined], ['stackStartFunction', undefined], ['diff', 'full'],
    ['actual', 1], ['expected', 2],
  ]) {
    Object.defineProperty(opts, k, {
      enumerable: true,
      get() { order.push(k); return v; },
    });
  }
  const e = new assert.AssertionError(opts);
  console.log('fault2_ae_order', order.join(','), e.diff, e.actual, e.expected);
}

// Fault 3: null vs undefined for diff, options, message
{
  const eNullDiff = new assert.AssertionError({ actual: 1, expected: 2, operator: '==', diff: null });
  const eUndefDiff = new assert.AssertionError({ actual: 1, expected: 2, operator: '==', diff: undefined });
  console.log('fault3_diff', eNullDiff.diff, eUndefDiff.diff);

  const aNull = new assert.Assert(null);
  const aUndef = new assert.Assert(undefined);
  console.log('fault3_Assert', aNull.equal === aNull.strictEqual, aUndef.equal === aUndef.strictEqual);
}

// Fault 5: Error.prepareStackTrace called only once for assert.ok(false), and non-writable stackTraceLimit
{
  const origPST = Error.prepareStackTrace;
  let pstCount = 0;
  try {
    Error.prepareStackTrace = (err, sites) => {
      pstCount++;
      return origPST ? origPST(err, sites) : String(err);
    };
    try { assert.ok(false); } catch (e) {}
  } finally {
    Error.prepareStackTrace = origPST;
  }
  console.log('fault5_pst_count', pstCount);

  const origDesc = Object.getOwnPropertyDescriptor(Error, 'stackTraceLimit');
  try {
    Object.defineProperty(Error, 'stackTraceLimit', { value: 5, writable: false, configurable: true });
    let threw = false;
    try { assert.strictEqual(1, 2); } catch (e) { threw = e instanceof assert.AssertionError; }
    console.log('fault5_ro_limit', threw, Error.stackTraceLimit);
  } finally {
    Object.defineProperty(Error, 'stackTraceLimit', origDesc);
  }
}

// Fault 9: Prototype objects, Arrays/Strings as prototypes, destructured Assert methods, new assert(...)
{
  const myA = new assert.Assert({ diff: 'full', skipPrototype: true });
  const { strictEqual, deepStrictEqual } = myA;
  class Foo { constructor() { this.a = 1; } }
  // Bound to instance: skipPrototype = true, diff = 'full'
  myA.deepStrictEqual(new Foo(), { a: 1 });
  let d1, d2;
  try { myA.strictEqual(1, 2); } catch (e) { d1 = e.diff; }
  // Destructured: loses `this`, falls back to diff = 'simple' and skipPrototype = false!
  try { strictEqual(1, 2); } catch (e) { d2 = e.diff; }
  let d3 = false;
  try { deepStrictEqual(new Foo(), { a: 1 }); } catch (e) { d3 = e instanceof assert.AssertionError; }
  console.log('fault9_destructure', d1, d2, d3);

  // Calling with `new` on constructible functions
  const inst1 = new assert(true);
  const inst2 = new assert.strictEqual(1, 1);
  const inst3 = new assert.strict(true);
  console.log('fault9_new', inst1 instanceof assert, inst2 instanceof assert.strictEqual, inst3 instanceof assert.strict);

  // Array and String objects as prototypes in deep comparison
  const arrProto = [10, 20];
  const oArr1 = Object.create(arrProto); oArr1.a = 1;
  const oArr2 = Object.create(arrProto); oArr2.a = 1;
  const strProto = new String('abc');
  const oStr1 = Object.create(strProto); oStr1.a = 1;
  const oStr2 = Object.create(strProto); oStr2.a = 1;
  console.log('fault9_proto_arr_str', util.isDeepStrictEqual(oArr1, oArr2), util.isDeepStrictEqual(oStr1, oStr2), util.isDeepStrictEqual(oArr1, oStr1));
}

// Fault 10: Getter in new Assert(options) mutating Assert.prototype.strictEqual mid-construction
{
  const origSE = assert.Assert.prototype.strictEqual;
  const customSE = function customSE() {};
  let res;
  try {
    const a = new assert.Assert({
      get diff() {
        assert.Assert.prototype.strictEqual = customSE;
        return 'simple';
      },
    });
    res = a.equal === customSE;
  } finally {
    assert.Assert.prototype.strictEqual = origSE;
  }
  console.log('fault10_late_proto', res);
}

// Adversarial edge cases: small Set live deletion, partial array live re-read, throws RegExp
// re-read, read-only Assert.prototype alias, Array.prototype.size getter, Symbol messages/throws,
// and async rejects/doesNotReject microtask order.
{
  // Small Set mutated by first entry getter
  const a = new Set();
  const obj = { get x() { a.delete(2); a.add(3); return 1; } };
  a.add(obj);
  a.add(2);
  const b = new Set([{ x: 1 }, 2]);
  console.log('edge_small_set_mut', util.isDeepStrictEqual(a, b));

  // Partial array mutated by actual index getter
  const exp = [1];
  const act = [];
  Object.defineProperty(act, 0, { enumerable: true, get() { exp[0] = 2; return 1; } });
  let partialRes = 'PASS';
  try { assert.partialDeepStrictEqual(act, exp); } catch (e) { partialRes = e.code; }
  console.log('edge_partial_arr_mut', partialRes);

  // Exception validator RegExp getter changes on second read
  let reads = 0;
  const errObj = { get message() { return ++reads === 1 ? 'ok' : 'wrong'; } };
  let throwsRes = 'PASS';
  try { assert.throws(() => { throw errObj; }, { message: /^ok$/ }); } catch (e) { throwsRes = e.code; }
  console.log('edge_throws_re_reread', throwsRes, reads);

  // Read-only Assert.prototype.equal throws TypeError in new Assert()
  const origDesc = Object.getOwnPropertyDescriptor(assert.Assert.prototype, 'equal');
  let roRes = 'NO_THROW';
  try {
    Object.defineProperty(assert.Assert.prototype, 'equal', { writable: false });
    new assert.Assert();
  } catch (e) {
    roRes = e.name;
  } finally {
    Object.defineProperty(assert.Assert.prototype, 'equal', origDesc);
  }
  console.log('edge_readonly_alias', roRes);

  // Inherited Array.prototype.size getter returning 0
  let sizeRes;
  try {
    Object.defineProperty(Array.prototype, 'size', { configurable: true, get() { return 0; } });
    sizeRes = util.isDeepStrictEqual([1], [2]);
  } finally {
    delete Array.prototype.size;
  }
  console.log('edge_arr_proto_size', sizeRes);

  // Symbol message in AssertionError / throws / doesNotThrow + stackTraceLimit preserved
  let symMsg = '';
  try { assert.equal(1, 2, Symbol('reason')); } catch (e) { symMsg = `${e.name}:${e.message}`; }
  let symThrows = 'PASS';
  try { assert.throws(() => { throw Symbol('boom'); }, /boom/); } catch (e) { symThrows = e.name; }
  let symDnt = 'PASS';
  try { assert.doesNotThrow(() => { throw Symbol('boom'); }, /boom/); } catch (e) { symDnt = e.code; }
  console.log('edge_symbol_str', symMsg, Error.stackTraceLimit, symThrows, symDnt);

  // Detached DataView throws TypeError (not equal to empty DataView)
  const dvAb = new ArrayBuffer(4);
  const detachedDv = new DataView(dvAb);
  dvAb.transfer();
  let dvRes = 'NO_THROW';
  try { dvRes = String(util.isDeepStrictEqual(detachedDv, new DataView(new ArrayBuffer(0)))); } catch (e) { dvRes = e.name; }
  console.log('edge_detached_dv', dvRes);

  // Partial array slow path re-reads actual getter after hole check
  let paReads = 0;
  const paAct = [];
  Object.defineProperty(paAct, 0, { enumerable: true, get() { return ++paReads === 1 ? 1 : 2; } });
  let paRes = 'PASS';
  try { assert.partialDeepStrictEqual(paAct, [1]); } catch (e) { paRes = e.code; }
  console.log('edge_partial_arr_reread', paRes, paReads);

  // Small Set replacing SetIteratorPrototype.next during first element comparison
  const setIterProto = Object.getPrototypeOf(new Set().values());
  const origSetNext = setIterProto.next;
  let smallSetNextRes;
  try {
    const sa = new Set([{ get x() { setIterProto.next = () => ({ value: 99, done: false }); return 1; } }, 2]);
    const sb = new Set([{ x: 1 }, 3]);
    smallSetNextRes = util.isDeepStrictEqual(sa, sb);
  } finally {
    setIterProto.next = origSetNext;
  }
  console.log('edge_small_set_next_live', smallSetNextRes);

  // Small Set where getter wraps Set.prototype.has after first match (must not reuse entry 0)
  const origSetHas2 = Set.prototype.has;
  let smallSetReuseRes;
  try {
    let wrapped = false;
    const g = {
      get x() {
        if (!wrapped) {
          wrapped = true;
          Set.prototype.has = function (v) { return origSetHas2.call(this, v); };
        }
        return 1;
      },
    };
    smallSetReuseRes = util.isDeepStrictEqual(new Set([g, { x: 1 }]), new Set([{ x: 1 }, { x: 2 }]));
  } finally {
    Set.prototype.has = origSetHas2;
  }
  console.log('edge_set_getter_inval_has', smallSetReuseRes);

  // Two vm.Script instances with the same absolute filename and assertion position
  const vm = require('node:vm');
  const sc1 = new vm.Script('assert(false)', { filename: '/ep9-same-vm-script-test.js' });
  const sc2 = new vm.Script('assert(0)', { filename: '/ep9-same-vm-script-test.js' });
  let vmMsg1 = '';
  let vmMsg2 = '';
  try { sc1.runInNewContext({ assert }); } catch (e) { vmMsg1 = e.message; }
  try { sc2.runInNewContext({ assert }); } catch (e) { vmMsg2 = e.message; }
  console.log('edge_vm_script_same_filename', JSON.stringify(vmMsg1), JSON.stringify(vmMsg2));

  // B1: Error.stackTraceLimit setter throwing on restore propagates cleanly
  {
    const origDesc = Object.getOwnPropertyDescriptor(Error, 'stackTraceLimit');
    let sets = 0;
    let res = 'NO_THROW';
    try {
      Object.defineProperty(Error, 'stackTraceLimit', {
        configurable: true,
        enumerable: true,
        get() { return 10; },
        set() {
          if (++sets === 2) throw new RangeError('restore_boom');
        },
      });
      try { assert.ok(false); } catch (e) { res = `${e.name}:${e.message}`; }
    } finally {
      Object.defineProperty(Error, 'stackTraceLimit', origDesc);
    }
    console.log('reg_b1_restore_throw', res, sets);
  }

  // B2: Error with depth-3 cause + extra properties clears cycle Memos.set on leave
  {
    const c1 = { p: { q: { r: 1 } } };
    const c2 = { p: { q: { r: 1 } } };
    const e1 = new Error('x', { cause: c1 });
    const e2 = new Error('x', { cause: c2 });
    e1.extra = c1;
    e2.extra = { p: { q: { r: 1 } } };

    const m1 = { p: { q: { r: 1 } } };
    const m2 = { p: { q: { r: 1 } } };
    const e3 = new Error('x', { cause: m1 });
    const e4 = new Error('x', { cause: m2 });
    Object.defineProperty(e3, 'a', { enumerable: true, get() { m1.p.q.r = 999; return 1; } });
    e4.a = 1;
    e3.b = m1;
    e4.b = m2;
    console.log('reg_b2_error_memos', util.isDeepStrictEqual(e1, e2), util.isDeepStrictEqual(e3, e4));
  }

  // B3: IteratorClose (.return()) on Set/Map/Iterator/Object prototypes and SetIteratorPrototype[Symbol.iterator]
  {
    const setIterProto = Object.getPrototypeOf(new Set().values());
    const mapIterProto = Object.getPrototypeOf(new Map().entries());
    const iterProto = Object.getPrototypeOf(setIterProto);
    const out = [];

    let setRet = 0;
    try {
      setIterProto.return = function () { setRet++; return { done: true }; };
      out.push(['set_ret', util.isDeepStrictEqual(new Set([1, 2]), new Set([9, 2])), setRet]);
    } finally {
      delete setIterProto.return;
    }

    let mapRet = 0;
    try {
      mapIterProto.return = function () { mapRet++; return { done: true }; };
      out.push(['map_ret', util.isDeepStrictEqual(new Map([[1, 1], [2, 2]]), new Map([[1, 9], [2, 2]])), mapRet]);
    } finally {
      delete mapIterProto.return;
    }

    let objRet = 0;
    try {
      Object.prototype.return = function () { objRet++; return { done: true }; };
      out.push(['obj_ret', util.isDeepStrictEqual(new Set([1, 2]), new Set([9, 2])), objRet]);
    } finally {
      delete Object.prototype.return;
    }

    const origSymIter = iterProto[Symbol.iterator];
    let symIterCalls = 0;
    try {
      iterProto[Symbol.iterator] = function () { symIterCalls++; return origSymIter.call(this); };
      out.push(['iter_sym', util.isDeepStrictEqual(new Set([1, 2]), new Set([1, 2])), symIterCalls > 0]);
    } finally {
      iterProto[Symbol.iterator] = origSymIter;
    }

    for (const r of out) console.log('reg_b3_iter', ...r);
  }

  // B4: partialDeepStrictEqual with detached TypedArray throws TypeError when a.byteLength >= b.byteLength
  {
    const ab = new ArrayBuffer(4);
    const detached = new Uint8Array(ab);
    ab.transfer();
    let r1 = 'NO_THROW';
    try { assert.partialDeepStrictEqual(new Uint8Array([1, 2]), detached); } catch (e) { r1 = e.name; }
    let r2 = 'NO_THROW';
    try { assert.partialDeepStrictEqual(detached, new Uint8Array([1, 2])); } catch (e) { r2 = e.code; }
    let r3 = 'OK';
    try { assert.partialDeepStrictEqual(detached, new Uint8Array(0)); } catch (e) { r3 = e.name; }
    console.log('reg_b4_detached_ta', r1, r2, r3);
  }

  // B5: AssertionError non-string operator coercion count and notDeepEqualUnequal branch
  {
    for (const [label, a, b, opName] of [
      ['eq_nde', 1, 1, 'notDeepEqual'],
      ['ne_nde', 1, 2, 'notDeepEqual'],
      ['ne_de', 1, 2, 'deepEqual'],
      ['ne_custom', 1, 2, 'customOp'],
    ]) {
      let calls = 0;
      const op = { toString() { calls++; return opName; } };
      const err = new assert.AssertionError({ actual: a, expected: b, operator: op });
      console.log('reg_b5_op', label, calls, JSON.stringify(err.message));
    }
  }

  // B6: AssertionError throws TypeError('invalid_argument') when super() returns a Proxy
  {
    const OrigProto = Object.getPrototypeOf(assert.AssertionError);
    let rProxy = 'NO_THROW';
    let rNonExt = 'NO_THROW';
    try {
      Object.setPrototypeOf(assert.AssertionError, function () { return new Proxy({}, {}); });
      try { new assert.AssertionError({ message: 'hi' }); } catch (e) { rProxy = `${e.name}:${e.message}`; }
    } finally {
      Object.setPrototypeOf(assert.AssertionError, OrigProto);
    }
    try {
      Object.setPrototypeOf(assert.AssertionError, function () { return Object.preventExtensions({}); });
      try { new assert.AssertionError({ message: 'hi' }); } catch (e) { rNonExt = e.name; }
    } finally {
      Object.setPrototypeOf(assert.AssertionError, OrigProto);
    }
    console.log('reg_b6_proxy_super', rProxy, rNonExt);
  }

  // Codex #1: Map/Set IteratorPrototype.return installed by getter during comparison
  {
    const mapIterProto = Object.getPrototypeOf(new Map().entries());
    const setIterProto = Object.getPrototypeOf(new Set().values());
    const out = [];

    let mapLateRet = 0;
    try {
      const g = { get x() { mapIterProto.return = function () { mapLateRet++; return { done: true }; }; return 1; } };
      const eq = util.isDeepStrictEqual(new Map([[1, g], [2, 2]]), new Map([[1, { x: 2 }], [2, 2]]));
      out.push(['map_late_ret', eq, mapLateRet]);
    } finally {
      delete mapIterProto.return;
    }

    let mapLateThrow = 'NO_THROW';
    try {
      const g = { get x() { mapIterProto.return = function () { throw new RangeError('late_close'); }; return 1; } };
      try { util.isDeepStrictEqual(new Map([[1, g], [2, 2]]), new Map([[1, { x: 2 }], [2, 2]])); } catch (e) { mapLateThrow = `${e.name}:${e.message}`; }
      out.push(['map_late_throw', mapLateThrow]);
    } finally {
      delete mapIterProto.return;
    }

    let setLateRet = 0;
    try {
      const g = { get x() { setIterProto.return = function () { setLateRet++; return { done: true }; }; return 1; } };
      const eq = util.isDeepStrictEqual(new Set([g, { x: 9 }]), new Set([{ x: 2 }, { x: 9 }]));
      out.push(['set_late_ret', eq, setLateRet]);
    } finally {
      delete setIterProto.return;
    }

    for (const r of out) console.log('reg_c1_late_return', ...r);
  }

  // Codex #2: partialDeepStrictEqual Set/Map size getter reread & BigInt size
  {
    const s1 = new Set([1, 2]);
    let reads = 0;
    Object.defineProperty(s1, 'size', { get() { return ++reads === 1 ? 0 : 2; } });
    let r1 = 'PASS';
    try { assert.partialDeepStrictEqual(s1, new Set([1])); } catch (e) { r1 = e.code || e.name; }

    const s2 = new Set([1, 2]);
    Object.defineProperty(s2, 'size', { value: 2n });
    let r2 = 'PASS';
    try { assert.partialDeepStrictEqual(s2, new Set([1])); } catch (e) { r2 = e.code || e.name; }

    const m1 = new Map([['a', 1], ['b', 2]]);
    Object.defineProperty(m1, 'size', { value: 2n });
    let r3 = 'PASS';
    try { assert.partialDeepStrictEqual(m1, new Map([['a', 1]])); } catch (e) { r3 = e.code || e.name; }
    console.log('reg_c2_partial_size', r1, reads, r2, r3);
  }

  // Codex #3: shrinking details array during AssertionError construction
  {
    const details = [
      { get message() { details.pop(); return 'm0'; }, actual: 1, expected: 2, operator: '==' },
      { message: 'm1', actual: 3, expected: 4, operator: '==' },
    ];
    const e = new assert.AssertionError({ actual: 1, expected: 2, operator: '==', details });
    const eBi = new assert.AssertionError({
      actual: 1,
      expected: 2,
      operator: '==',
      details: { length: 1n, 0: { message: 'bi', actual: 1, expected: 2, operator: '==' } },
    });
    console.log('reg_c3_details_shrink', e['message 0'], 'message 1' in e, eBi['message 0'], 'message 1' in eBi);

    // Proxy array with fractional length 1.5 and singleton Set with BigInt size 1n
    const p1 = new Proxy([1, 2], { get(t, k, r) { return k === 'length' ? 1.5 : Reflect.get(t, k, r); } });
    const p2 = new Proxy([1, 3], { get(t, k, r) { return k === 'length' ? 1.5 : Reflect.get(t, k, r); } });
    const sb1 = new Set([{ x: 1 }]);
    Object.defineProperty(sb1, 'size', { value: 1n });
    let sbRes = 'PASS';
    try { assert.partialDeepStrictEqual(sb1, new Set([{ x: 1 }])); } catch (err) { sbRes = err.code || err.name; }
    console.log('reg_c3_proxy_and_bigint_set', util.isDeepStrictEqual(p1, p2), sbRes);
  }

  // Codex #4: large Myers diff preserves edit ordering (1026 and 2100 'a' vs 'b' with colors)
  {
    const origFC = process.env.FORCE_COLOR;
    const out = [];
    try {
      process.env.FORCE_COLOR = '1';
      for (const n of [1026, 2100]) {
        try { assert.strictEqual('a'.repeat(n), 'b'); } catch (e) {
          out.push([n, e.message.slice(-40)]);
        }
      }
    } finally {
      if (origFC === undefined) delete process.env.FORCE_COLOR;
      else process.env.FORCE_COLOR = origFC;
    }
    for (const [n, tail] of out) console.log('reg_c4_large_myers', n, JSON.stringify(tail));
  }
}

// Surface descriptors of assert, assert/strict, Assert, Assert.prototype, AssertionError, AssertionError.prototype
function describeObj(label, obj, skip = []) {
  for (const k of Reflect.ownKeys(obj)) {
    const ks = typeof k === 'symbol' ? k.toString() : k;
    if (skip.includes(ks)) continue;
    const d = Object.getOwnPropertyDescriptor(obj, k);
    const v = d.value;
    const info = typeof v === 'function'
      ? `fn:${v.name}:${v.length}:${'prototype' in v}:${Object.getOwnPropertyDescriptor(v, 'prototype')?.writable ?? '-'}`
      : typeof v;
    console.log(label, ks, d.writable, d.enumerable, d.configurable, info);
  }
}

describeObj('assert', assert, ['CallTracker']);
describeObj('strict', strictAssert, ['CallTracker']);
describeObj('Assert.proto', assert.Assert.prototype);
describeObj('AE.proto', assert.AssertionError.prototype);
console.log('identities',
  assert.ok === assert,
  strictAssert.ok === assert,
  strictAssert.strict === strictAssert,
  strictAssert.equal === assert.strictEqual,
  strictAssert.deepEqual === assert.deepStrictEqual,
  strictAssert.notEqual === assert.notStrictEqual,
  strictAssert.notDeepEqual === assert.notDeepStrictEqual,
  assert.Assert.prototype.ok !== assert.ok,
  assert.fail === assert.Assert.prototype.fail,
);

// Async microtask ordering for rejects / doesNotReject (matches Node's outer await waitForActual).
(async () => {
  let ready1 = false;
  const p1 = assert.rejects(Promise.reject('x'), () => ready1);
  Promise.resolve().then(() => { ready1 = true; });
  let r1 = 'PASS';
  try { await p1; } catch (e) { r1 = e.code || e.name; }

  let ready2 = false;
  const p2 = assert.doesNotReject(Promise.reject('x'), () => ready2);
  Promise.resolve().then(() => { ready2 = true; });
  let r2 = 'PASS';
  try { await p2; } catch (e) { r2 = e.code || String(e); }

  let step = 0;
  let r3Step = -1;
  let r3Code = '';
  const p3 = assert.rejects(5).catch((e) => { r3Step = step; r3Code = e.code; });
  Promise.resolve().then(() => { step = 1; }).then(() => { step = 2; });
  await p3;

  // Thenable rejection reason adopted by waitForActual before validator runs
  const thenableRej = { then(_, rej) { rej(new RangeError('inner_then')); } };
  let r4 = 'PASS';
  try { await assert.rejects(Promise.reject(thenableRej), () => true); } catch (e) { r4 = `${e.name}:${e.message}`; }

  // Same-realm Promise rejection reason with overridden .then (fulfilling to different error or rejecting)
  const pOverFul = Promise.resolve(new TypeError('inner_ful'));
  pOverFul.then = (res) => res(new RangeError('override_ful'));
  let r5 = '';
  await assert.rejects(Promise.reject(pOverFul), (err) => { r5 = `${err.name}:${err.message}`; return true; });

  const pOverRej = Promise.resolve('ok');
  pOverRej.then = (_, rej) => rej(new SyntaxError('override_rej'));
  let r6 = 'PASS';
  try { await assert.rejects(Promise.reject(pOverRej), () => true); } catch (e) { r6 = `${e.name}:${e.message}`; }

  console.log('edge_async_microtask', r1, r2, r3Step, r3Code, r4, r5, r6);
})();
