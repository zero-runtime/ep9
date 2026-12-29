// stress-every: 97
'use strict';

// Post-require primordial monkeypatching test (before first access to lazy primordials/defaults).
const util = require('node:util');
const assert = require('node:assert');

const origObjToString = Object.prototype.toString;
const origJsonStringify = JSON.stringify;
const origObjectKeys = Object.keys;
const origFnBind = Function.prototype.bind;
const origStrToUpper = String.prototype.toUpperCase;
const origParseInt = Number.parseInt;
const origParseFloat = Number.parseFloat;
const origIsArray = Array.isArray;

function hexCodes(s) {
  let out = '';
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    out += c >= 0x20 && c < 0x7f ? s[i] : '\\u' + c.toString(16).padStart(4, '0');
  }
  return out;
}

// 1. Lazy internals stay immune to post-require global monkeypatching.
// Capture output before printing so Node 25/26 piped stdout init never sees patched Function.prototype.bind.
{
  const origEmit = process.emitWarning;
  const depCodes = [];
  const lines = [];
  process.emitWarning = (m, t, c) => { depCodes.push(c || t || m); };
  Object.prototype.toString = () => '[object Hijacked]';
  JSON.stringify = () => '"HIJACKED"';
  Object.keys = () => ['hijacked'];
  Function.prototype.bind = () => { throw new Error('bind hijacked'); };
  String.prototype.toUpperCase = () => 'HIJACKED';
  Number.parseInt = () => 9999;
  Number.parseFloat = () => 9999.5;
  Array.isArray = () => false;
  try {
    lines.push('lazy fmt json flat: ' + util.format('%s:%d:%j', 'item', 7, { a: 1, b: 'ok', c: true }));
    lines.push('lazy fmt json nested: ' + util.format('%j', { a: { b: 2 } }));
    lines.push('lazy fmt int float: ' + util.format('%i %f', '42px', '3.5px'));
    lines.push('lazy inspect: ' + util.inspect({ a: 1 }));
    lines.push('lazy extend: ' + origJsonStringify(util._extend({ a: 1 }, { b: 2 })));
    lines.push('lazy isArray: ' + util.isArray([1]) + ' ' + util.isArray({}));
    const dl = util.debuglog('lazy_sec');
    lines.push('lazy debuglog: ' + typeof dl + ' ' + dl.enabled);
    const pCb = new Proxy(async function f(x) { return x; }, {});
    const cb = util.callbackify(pCb);
    lines.push('lazy callbackify: ' + cb.name + ' ' + cb.length);
  } finally {
    Object.prototype.toString = origObjToString;
    JSON.stringify = origJsonStringify;
    Object.keys = origObjectKeys;
    Function.prototype.bind = origFnBind;
    String.prototype.toUpperCase = origStrToUpper;
    Number.parseInt = origParseInt;
    Number.parseFloat = origParseFloat;
    Array.isArray = origIsArray;
    process.emitWarning = origEmit;
  }
  for (const line of lines) console.log(line);
  console.log('lazy depCodes:', depCodes.join(','));
}

// 2. Lazy util.inspect.defaultOptions & util.promisify own keys & util.types lazy prototypes.
{
  console.log('promisify keys:', Reflect.ownKeys(util.promisify).map(String).join(','));
  console.log('setTimeout custom:', typeof setTimeout[util.promisify.custom]);
  console.log('types isView:', util.types.isArrayBufferView === ArrayBuffer.isView);
  console.log('types ctor proto:', typeof util.types.isTypedArray.prototype, util.types.isTypedArray.prototype.constructor === util.types.isTypedArray);
  const d1 = util.inspect.defaultOptions;
  const d2 = util.inspect.defaultOptions;
  console.log('defaultOptions:', d1 === d2, Object.isSealed(d1), d1.colors, d1.numericSeparator);
  let badCode = '';
  try { util.inspect.defaultOptions = null; } catch (e) { badCode = e.code; }
  console.log('defaultOptions null err:', badCode);
}

// 3. util.format & util.formatWithOptions: fast & slow paths, json edge cases, lone surrogates, defaultOptions.
{
  console.log('fmt 0:', JSON.stringify(util.format()));
  console.log('fmt 1:', JSON.stringify(util.format('%%')));
  console.log('fmt plain:', util.format('hello', 'world', 123, -0, NaN, Infinity, -Infinity, true, false, null, undefined, Symbol('k'), 1000n));
  console.log('fmt non-str first:', util.format(123, -0, true, { a: 1 }));
  for (const args of [
    ['%s %%', 'a'],
    ['%% %s', 'a'],
    ['%s %% %s', 'a'],
    ['%s %s %%', 'a'],
    ['%%%', 'a'],
    ['%q%', 'a'],
    ['%q%s', 'a'],
    ['%q%%', 'a'],
    ['%%s', 'a'],
    ['%%%s', 'a'],
    ['%c%s', 'color:red', 'hi'],
    ['%s %d %i %f', Symbol('s'), Symbol('d'), Symbol('i'), Symbol('f')],
    ['%s %d %j', -0, -0, -0],
    ['%j %j %j %j %j', undefined, Symbol('x'), NaN, Infinity, () => {}],
    ['%j %j %j', new Number(5), new String('hi'), new Boolean(false)],
  ]) {
    console.log('fmt spec:', util.format(...args));
  }

  // Lone surrogates preserved in format string and %s, escaped in %j.
  console.log('fmt lone:', hexCodes(util.format('a\ud800b %s %j', 'c\udc00d', 'e\ud800f')));

  // %j plain object with long escape-heavy key (hits key length / worst-case bound checks).
  const escKey = '\u0000'.repeat(2000);
  const oEscKey = { [escKey]: 'ok' };
  const sEscKey = util.format('%j', oEscKey);
  console.log('fmt json esc key len:', sEscKey.length, sEscKey.endsWith(':"ok"}'));

  // %j plain object edge cases (undefined/symbol values, long string >1024, non-ASCII keys, >16 fields,
  // non-enumerable props, non-enumerable BigInt, integer keys, symbol keys, null proto, toJSON, circular).
  const longVal = 'x'.repeat(1100);
  const oMixed = { a: undefined, b: longVal, c: Symbol('s'), d: 1, 'caf\u00e9': -0, '\ud800': NaN };
  const sMixed = util.format('%j', oMixed);
  console.log('fmt json mixed len:', sMixed.length, sMixed.includes('"d":1'), sMixed.includes('"caf\u00e9":0'));

  const o17 = {};
  for (let i = 0; i < 17; i++) o17['k' + i] = i;
  console.log('fmt json 17:', util.format('%j', o17));

  const oNonEnum = { a: 1 };
  Object.defineProperty(oNonEnum, 'hidden', { enumerable: false, value: 99n });
  console.log('fmt json non-enum bigint:', util.format('%j', oNonEnum));

  const oIdx = { 0: 'z', a: 1 };
  console.log('fmt json idx:', util.format('%j', oIdx));

  const oSym = { [Symbol('s')]: 1, a: 2 };
  console.log('fmt json sym:', util.format('%j', oSym));

  const oNull = Object.assign(Object.create(null), { x: 1, y: 'a' });
  console.log('fmt json nullproto:', util.format('%j', oNull));

  const oToJson = { a: 1 };
  Object.defineProperty(oToJson, 'toJSON', { enumerable: false, value() { return { custom: 42 }; } });
  console.log('fmt json non-enum toJSON:', util.format('%j', oToJson));

  Object.prototype.toJSON = () => 'PROTO_JSON';
  try {
    console.log('fmt json proto toJSON:', util.format('%j %j', 42, { a: 1 }));
  } finally {
    delete Object.prototype.toJSON;
  }

  BigInt.prototype.toJSON = function () { return this.toString() + 'n'; };
  try {
    console.log('fmt json bigint toJSON:', util.format('%j %j', 123n, { n: 456n }));
  } finally {
    delete BigInt.prototype.toJSON;
  }

  const circ = { a: 1 };
  circ.self = circ;
  console.log('fmt json circular:', util.format('%j', circ));

  let getterErr = '';
  try {
    util.format('%j', { get x() { throw new RangeError('boom'); } });
  } catch (e) {
    getterErr = e.name + ':' + e.message;
  }
  console.log('fmt json getter err:', getterErr);

  // Live defaultOptions mutations (including mid-format mutation and console.log fallback).
  util.inspect.defaultOptions = { numericSeparator: true };
  try {
    console.log('fmt sep on:', util.format('%d', 10000), util.format('x', 10000), util.format('x', 10000n));
    console.log('fmt sep override false:', util.formatWithOptions({ numericSeparator: false }, '%d', 10000));
    console.log('fmt sep override null:', util.formatWithOptions({ numericSeparator: null }, '%d', 10000));
    util.inspect.defaultOptions.colors = true;
    console.log('fmt colors on:', hexCodes(util.format('x', 10000)));
    util.inspect.defaultOptions.colors = false;
  } finally {
    util.inspect.defaultOptions.numericSeparator = false;
    util.inspect.defaultOptions.colors = false;
  }

  // Mid-format mutation of defaultOptions during %s toString().
  const mutator = {
    toString() {
      util.inspect.defaultOptions.numericSeparator = true;
      return 'M';
    },
  };
  try {
    console.log('fmt mid-mutate:', util.format('%s %d', mutator, 10000));
  } finally {
    util.inspect.defaultOptions.numericSeparator = false;
  }
}

// 4. util.isDeepStrictEqual & assert.* on Map/Set (fast paths, edge values, prototype mutations).
{
  const m1 = new Map([['a', 1], ['b', undefined], [NaN, 3]]);
  const m2 = new Map([['a', 1], ['b', undefined], [NaN, 3]]);
  const m3 = new Map([['a', 1], ['c', undefined], [NaN, 3]]);
  console.log('map basic:', util.isDeepStrictEqual(m1, m2), util.isDeepStrictEqual(m1, m3));
  console.log('map empty:', util.isDeepStrictEqual(new Map(), new Map()), util.isDeepStrictEqual(new Set(), new Set()));

  // +0 vs -0 keys & values in strict vs loose.
  const mz1 = new Map([[0, 0]]);
  const mz2 = new Map([[-0, -0]]);
  console.log('map zero strict:', util.isDeepStrictEqual(mz1, mz2));
  let looseZero = true;
  try { assert.deepEqual(mz1, mz2); } catch { looseZero = false; }
  console.log('map zero loose:', looseZero);

  // Partial Map/Set comparisons.
  let partialMapOk = true;
  try { assert.partialDeepStrictEqual(new Map([['a', 1], ['b', 2]]), new Map([['b', 2]])); } catch { partialMapOk = false; }
  let partialSetOk = true;
  try { assert.partialDeepStrictEqual(new Set(['a', 'b']), new Set(['b'])); } catch { partialSetOk = false; }
  console.log('partial coll:', partialMapOk, partialSetOk);

  // Own properties on Map/Set bypass plain collection fast path.
  const mo1 = new Map([['a', 1]]); mo1.extra = 1;
  const mo2 = new Map([['a', 1]]); mo2.extra = 2;
  const mo3 = new Map([['a', 1]]); mo3.extra = 1;
  console.log('map own props:', util.isDeepStrictEqual(mo1, mo2), util.isDeepStrictEqual(mo1, mo3));

  // Subclass with skipPrototype=false vs skipPrototype=true.
  class SubMap extends Map {}
  const sm1 = new SubMap([['a', 1]]);
  const sm2 = new Map([['a', 1]]);
  console.log('map subclass:', util.isDeepStrictEqual(sm1, sm2), util.isDeepStrictEqual(sm1, sm2, true));

  // Prototype mutations AFTER cache warm!
  const wm1 = new Map([['a', 1], ['b', 2]]);
  const wm2 = new Map([['a', 1], ['b', 2]]);
  const ws1 = new Set(['a', 'b']);
  const ws2 = new Set(['a', 'b']);
  // Warm caches:
  util.isDeepStrictEqual(wm1, wm2);
  util.isDeepStrictEqual(ws1, ws2);

  // 4a. Overwrite writable Map.prototype.get
  const origMapGet = Map.prototype.get;
  let mapGetCalls = 0;
  Map.prototype.get = function (k) { mapGetCalls++; return origMapGet.call(this, k); };
  try {
    console.log('map proto get:', util.isDeepStrictEqual(wm1, wm2), mapGetCalls > 0);
  } finally {
    Map.prototype.get = origMapGet;
  }

  // 4b. Overwrite writable Set.prototype.has
  const origSetHas = Set.prototype.has;
  let setHasCalls = 0;
  Set.prototype.has = function (k) { setHasCalls++; return origSetHas.call(this, k); };
  try {
    console.log('set proto has:', util.isDeepStrictEqual(ws1, ws2), setHasCalls > 0);
  } finally {
    Set.prototype.has = origSetHas;
  }

  // 4c. Overwrite writable Map.prototype.constructor (must be observed in strict mode!)
  const origMapCtor = Map.prototype.constructor;
  Map.prototype.constructor = Object;
  try {
    const customCtorMap = new Map([['a', 1]]);
    customCtorMap.constructor = Map;
    console.log('map proto ctor:', util.isDeepStrictEqual(wm1, wm2), util.isDeepStrictEqual(new Map([['a', 1]]), customCtorMap));
  } finally {
    Map.prototype.constructor = origMapCtor;
  }

  // 4d. Overwrite MapIteratorPrototype.next and SetIteratorPrototype.next
  const mapIterProto = Object.getPrototypeOf(wm1.entries());
  const origMapNext = mapIterProto.next;
  let mapNextCalls = 0;
  mapIterProto.next = function () { mapNextCalls++; return origMapNext.call(this); };
  try {
    console.log('map iter next:', util.isDeepStrictEqual(wm1, wm2), mapNextCalls > 0);
  } finally {
    mapIterProto.next = origMapNext;
  }

  const setIterProto = Object.getPrototypeOf(ws1.values());
  const origSetNext = setIterProto.next;
  let setNextCalls = 0;
  setIterProto.next = function () { setNextCalls++; return origSetNext.call(this); };
  try {
    console.log('set iter next:', util.isDeepStrictEqual(ws1, ws2), setNextCalls > 0);
  } finally {
    setIterProto.next = origSetNext;
  }

  // 4e. Add return() on MapIteratorPrototype -> observed on early mismatch!
  let mapRetCalls = 0;
  mapIterProto.return = function () { mapRetCalls++; return { done: true, value: undefined }; };
  try {
    const d1 = new Map([['a', 1], ['b', 2]]);
    const d2 = new Map([['a', 9], ['b', 2]]);
    console.log('map iter return:', util.isDeepStrictEqual(d1, d2), mapRetCalls);
  } finally {
    delete mapIterProto.return;
  }

  // 4f. Add return() on SetIteratorPrototype -> observed on early mismatch!
  let setRetCalls = 0;
  setIterProto.return = function () { setRetCalls++; return { done: true, value: undefined }; };
  try {
    const d1 = new Set(['a', 'b']);
    const d2 = new Set(['x', 'b']);
    console.log('set iter return:', util.isDeepStrictEqual(d1, d2), setRetCalls);
  } finally {
    delete setIterProto.return;
  }

  // 4g. Redefine Map.prototype[Symbol.toStringTag] & Map.prototype.size (structural prototype changes).
  const origTagDesc = Object.getOwnPropertyDescriptor(Map.prototype, Symbol.toStringTag);
  let tagReads = 0;
  Object.defineProperty(Map.prototype, Symbol.toStringTag, {
    get() { tagReads++; return 'Map'; },
    configurable: true,
  });
  try {
    console.log('map tag getter:', util.isDeepStrictEqual(wm1, wm2), tagReads > 0);
  } finally {
    Object.defineProperty(Map.prototype, Symbol.toStringTag, origTagDesc);
  }

  const origSizeDesc = Object.getOwnPropertyDescriptor(Map.prototype, 'size');
  let sizeReads = 0;
  Object.defineProperty(Map.prototype, 'size', {
    get() { sizeReads++; return origSizeDesc.get.call(this); },
    configurable: true,
  });
  try {
    console.log('map size getter:', util.isDeepStrictEqual(wm1, wm2), sizeReads > 0);
  } finally {
    Object.defineProperty(Map.prototype, 'size', origSizeDesc);
  }

  // 4h. Value-only Object.defineProperty(Map/Set.prototype, Symbol.toStringTag, { value: undefined })
  // after warming caches (preserves writable:false, enumerable:false, configurable:true so proto_epoch
  // does not bump; must still invalidate fast path and match Node!).
  {
    const dm1 = new Map([['a', 1]]), dm2 = new Map([['a', 2]]);
    const ds1 = new Set([1]), ds2 = new Set([2]);
    // Re-warm both caches:
    util.isDeepStrictEqual(wm1, wm2);
    util.isDeepStrictEqual(ws1, ws2);
    const origMapTag = Object.getOwnPropertyDescriptor(Map.prototype, Symbol.toStringTag);
    const origSetTag = Object.getOwnPropertyDescriptor(Set.prototype, Symbol.toStringTag);
    Object.defineProperty(Map.prototype, Symbol.toStringTag, { value: undefined });
    Object.defineProperty(Set.prototype, Symbol.toStringTag, { value: undefined });
    try {
      console.log('coll undef tag:', util.isDeepStrictEqual(dm1, dm2), util.isDeepStrictEqual(ds1, ds2));
    } finally {
      Object.defineProperty(Map.prototype, Symbol.toStringTag, origMapTag);
      Object.defineProperty(Set.prototype, Symbol.toStringTag, origSetTag);
    }
  }

  // 4i. Mid-comparison mutation from getter inside Map value!
  let midMutatedGet = 0;
  const evil1 = { get v() { Map.prototype.get = function (k) { midMutatedGet++; return origMapGet.call(this, k); }; return 1; } };
  const evil2 = { v: 1 };
  const mm1 = new Map([['first', evil1], ['second', 2]]);
  const mm2 = new Map([['first', evil2], ['second', 2]]);
  try {
    console.log('map mid-mutate:', util.isDeepStrictEqual(mm1, mm2), midMutatedGet > 0);
  } finally {
    Map.prototype.get = origMapGet;
  }
}
