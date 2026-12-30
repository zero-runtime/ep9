// stress-every: 101
'use strict';
// Twin regressions for all 7 round-1 adversarial findings against Node 24.22.1.
const util = require('node:util');
const { Worker } = require('node:worker_threads');

function hexCodes(s) {
  const out = [];
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    out.push(c >= 0x20 && c < 0x7f ? s[i] : '\\u' + c.toString(16).padStart(4, '0'));
  }
  return out.join('');
}

// 1. Inspect: stylizer returning a lone surrogate & literal U+FFFF function/error/regexp names
// alongside a lone surrogate custom inspect must never double-escape or corrupt either side.
{
  const styled = util.inspect('hi', { stylize(t) { return t + '\ud800'; } });
  console.log('inspect stylize lone:', hexCodes(styled));

  const idStyled = util.inspect('a\uffffd800', { stylize(t) { return t; } });
  console.log('inspect id stylize ffff:', hexCodes(idStyled));

  const fn = Object.defineProperty(function () {}, 'name', { value: '\uffffd800' });
  const loneObj = { [util.inspect.custom]() { return '\ud800'; } };
  const err = new Error('\uffffd800');
  err.stack = 'Error: \uffffd800';
  const rx = /\uffffd800/;
  const mixed = { fn, loneObj, err, rx, boxed: new String('\uffffd800') };
  console.log('inspect mixed ffff+lone:', hexCodes(util.inspect(mixed)));

  // Sorted object with lone surrogate + ordinary keys stops at first differing UTF-16 unit.
  const big = { z: 'x'.repeat(200), a: 'y'.repeat(200), m: loneObj };
  const sortedOut = util.inspect(big, { sorted: true });
  console.log('inspect sorted mixed:', sortedOut.indexOf('a:') < sortedOut.indexOf('m:'), sortedOut.indexOf('m:') < sortedOut.indexOf('z:'));

  // Exact breakLength boundary with lone-surrogate tag and literal U+FFFF tag.
  for (const tag of ['T\ud800', 'T\uffff']) {
    const obj = { a: 1 };
    Object.defineProperty(obj, Symbol.toStringTag, { value: tag });
    for (const bl of [32, 33, 34]) {
      const out = util.inspect(obj, { breakLength: bl });
      console.log('inspect break' + bl + ':', hexCodes(tag), out.includes('\n'), hexCodes(out));
    }
  }

  // Symbol keys escape lone surrogates (unlike standalone symbols), affecting sort order.
  const symLone = Symbol('a\ud800');
  console.log('inspect sym standalone:', JSON.stringify(util.inspect(symLone)));
  console.log('inspect sym key:', JSON.stringify(util.inspect({ [symLone]: 1 })));
  console.log('inspect sym sorted:', JSON.stringify(util.inspect({ [Symbol('az')]: 1, [symLone]: 2 }, { sorted: true })));

  // Inherited Array.prototype[0] setter must not corrupt Proxy callbackify descriptors or styleText errors.
  let arraySetterCalls = 0;
  Object.defineProperty(Array.prototype, 0, {
    set() { arraySetterCalls++; },
    configurable: true,
  });
  try {
    const pOne = new Proxy(async function one(a) { return a; }, {});
    const cbOne = util.callbackify(pOne);
    let styleErrHasRed = false;
    try { util.styleText('not_a_color', 'x', { validateStream: false }); } catch (e) {
      styleErrHasRed = e.message.includes("'red'");
    }
    console.log('array proto setter:', arraySetterCalls, cbOne.name, cbOne.length, styleErrHasRed);
  } finally {
    delete Array.prototype[0];
  }
}

// 2. util.styleText: reentrant color getter on inspect.colors must not restart cache init
//    + 6. util.debuglog: long near-miss wildcard suffix finishes instantaneously.
//    (Run workers sequentially for deterministic output order.)
function runWorker(code, opts) {
  return new Promise((resolve, reject) => {
    const w = new Worker(code, { eval: true, ...opts });
    w.on('message', resolve);
    w.on('error', reject);
  });
}

const asyncDone = (async () => {
  const m = await runWorker(`
    const { parentPort } = require('node:worker_threads');
    const util = require('node:util');
    let calls = 0;
    Object.defineProperty(util.inspect.colors, 'grey', {
      get() {
        calls++;
        if (calls > 1) throw new Error('reentered:' + calls);
        util.styleText('red', 'inner', { validateStream: false });
        return [90, 39];
      },
      configurable: true,
      enumerable: false,
    });
    const out = util.styleText('grey', 'outer', { validateStream: false });
    parentPort.postMessage({ calls, out });
  `, {});
  console.log('styleText reentrant getter:', m.calls, JSON.stringify(m.out));

  const en = await runWorker(`
    const { parentPort } = require('node:worker_threads');
    const util = require('node:util');
    const log = util.debuglog('a'.repeat(30000));
    parentPort.postMessage(log.enabled);
  `, { env: { NODE_DEBUG: '*' + 'a'.repeat(5000) + 'b' } });
  console.log('debuglog long near-miss:', en);

  // Many short wildcard segments (`*a` repeated 200 times + `*`, 8000x tested in Rust unit tests).
  const enMany = await runWorker(`
    const { parentPort } = require('node:worker_threads');
    const util = require('node:util');
    const log = util.debuglog('a'.repeat(200));
    parentPort.postMessage(log.enabled);
  `, { env: { NODE_DEBUG: '*a'.repeat(200) + '*' } });
  console.log('debuglog many-star linear:', enMany);

  // Reentrant Proxy ownKeys trap on inspect.colors calling styleText('none', ...).
  const proxyRes = await runWorker(`
    const { parentPort } = require('node:worker_threads');
    const util = require('node:util');
    let traps = 0;
    const real = util.inspect.colors;
    util.inspect.colors = new Proxy(real, {
      ownKeys(t) {
        traps++;
        if (traps > 1) throw new Error('ownKeys-reentered:' + traps);
        util.styleText('none', 're', { validateStream: false });
        return Reflect.ownKeys(t);
      },
    });
    const out = util.styleText('red', 'ok', { validateStream: false });
    parentPort.postMessage({ traps, out });
  `, {});
  console.log('styleText proxy ownKeys:', proxyRes.traps, JSON.stringify(proxyRes.out));

  // UTF-16 slices of two-byte strings match Latin-1 literals in styleText & getColorDepth.
  const u16Res = await runWorker(`
    const { parentPort } = require('node:worker_threads');
    const util = require('node:util');
    const tty = require('node:tty');
    const origPlat = Object.getOwnPropertyDescriptor(process, 'platform');
    Object.defineProperty(process, 'platform', { value: 'linux', configurable: true });
    let depth;
    try {
      depth = tty.WriteStream.prototype.getColorDepth({ TERM_PROGRAM: ('\u2603Apple_Terminal!').slice(1, -1) });
    } finally {
      Object.defineProperty(process, 'platform', origPlat);
    }
    const s1 = util.styleText(('\u2603strikethrough').slice(1), 'x', { validateStream: false });
    util.inspect.colors.strikethrough = [31, 39];
    const s2 = util.styleText(('\u2603strikethrough').slice(1), 'x', { validateStream: false });
    const sNone = util.styleText(('\u2603none').slice(1), 'x', { validateStream: false });
    const sHex = util.styleText(('\u2603#f0a').slice(1), 'x', { validateStream: false });
    parentPort.postMessage({ depth, same: s1 === s2, sNone, sHex });
  `, {});
  console.log('utf16 ascii slices:', u16Res.depth, u16Res.same, JSON.stringify(u16Res.sNone), JSON.stringify(u16Res.sHex));

  // Custom style code read + Default ToPrimitive coercion order (valueOf before reading [1]).
  const orderRes = await runWorker(`
    const { parentPort } = require('node:worker_threads');
    const util = require('node:util');
    const log = [];
    util.inspect.colors.red = {
      get 0() { log.push('get0'); return { valueOf() { log.push('val0'); return 31; }, toString() { log.push('str0'); return '0'; } }; },
      get 1() { log.push('get1'); return { valueOf() { log.push('val1'); return 39; }, toString() { log.push('str1'); return '9'; } }; },
    };
    const out = util.styleText(['red'], 'z', { validateStream: false });
    parentPort.postMessage({ log: log.join(','), out });
  `, {});
  console.log('styleText code order:', orderRes.log, JSON.stringify(orderRes.out));
  // Custom `#...` keys registered in inspect.colors BEFORE first styleText call use cache on string path.
  const hashRes = await runWorker(`
    const { parentPort } = require('node:worker_threads');
    const util = require('node:util');
    util.inspect.colors['#abc'] = [91, 39];
    util.inspect.colors['#alert'] = [92, 39];
    const sAbc = util.styleText('#abc', 'x', { validateStream: false });
    const aAbc = util.styleText(['#abc'], 'x', { validateStream: false });
    const sAlert = util.styleText('#alert', 'x', { validateStream: false });
    let aAlertErr = '';
    try { util.styleText(['#alert'], 'x', { validateStream: false }); } catch (e) { aAlertErr = e.code; }
    parentPort.postMessage({ sAbc, aAbc, sAlert, aAlertErr });
  `, {});
  console.log('styleText custom # keys:', JSON.stringify(hashRes));

  // Legacy ES /i canonicalization: non-ASCII long-s does not match ASCII S in NODE_DEBUG,
  // supplementary Deseret U+10428 does not fold to U+10400 under legacy /i, and U+FFFD does not
  // match a lone surrogate U+D800.
  const foldRes = await runWorker(`
    const { parentPort } = require('node:worker_threads');
    const util = require('node:util');
    parentPort.postMessage([
      util.debuglog('tls').enabled,
      util.debuglog('fs').enabled,
      util.debuglog('tl\\u017f').enabled,
      util.debuglog('\\u{10428}').enabled,
      util.debuglog('\\u{10400}').enabled,
      util.debuglog('\\ud800').enabled,
      util.debuglog('\\ufffd').enabled,
    ]);
  `, { env: { NODE_DEBUG: 'tl\u017f,f\u017f,\u{10428},\ufffd' } });
  const deseretUpper = await runWorker(`
    const { parentPort } = require('node:worker_threads');
    const util = require('node:util');
    parentPort.postMessage([
      util.debuglog('\\u{10428}').enabled,
      util.debuglog('\\u{10400}').enabled,
    ]);
  `, { env: { NODE_DEBUG: '\u{10400}' } });
  console.log('debuglog legacy ci fold:', JSON.stringify(foldRes), JSON.stringify(deseretUpper));
})();

// 3. util.callbackify: throwing name/length getter on callback throws synchronously BEFORE original runs.
{
  let origRan = 0;
  const wrapped = util.callbackify(async () => { origRan++; return 1; });
  const cb = () => {};
  Object.defineProperty(cb, 'name', { get() { throw new Error('name-getter-boom'); }, configurable: true });
  try {
    wrapped(cb);
    console.log('callbackify getter: NO_THROW');
  } catch (e) {
    console.log('callbackify getter:', e.message, 'origRan:', origRan);
  }

  // Proxy callback trap order runs before original.
  const traps = [];
  let origRan2 = 0;
  const wrapped2 = util.callbackify(async () => { origRan2++; return 2; });
  const pCb = new Proxy(() => {}, {
    getOwnPropertyDescriptor(t, k) {
      traps.push('gopd:' + String(k));
      return Reflect.getOwnPropertyDescriptor(t, k);
    },
    get(t, k, r) {
      traps.push('get:' + String(k));
      return Reflect.get(t, k, r);
    },
  });
  wrapped2(pCb);
  console.log('callbackify proxy traps:', traps.join(','), 'origRan2:', origRan2);
}

// 4. util.inherits: second read of superCtor.prototype is used (and can change or throw).
{
  let reads = 0;
  const proto1 = { from: 1 };
  const superCtor = {};
  Object.defineProperty(superCtor, 'prototype', {
    get() { reads++; return reads === 1 ? proto1 : null; },
    configurable: true,
  });
  function Sub() {}
  util.inherits(Sub, superCtor);
  console.log('inherits 2nd read null:', reads, Object.getPrototypeOf(Sub.prototype));

  let reads2 = 0;
  const superCtor2 = {};
  Object.defineProperty(superCtor2, 'prototype', {
    get() {
      reads2++;
      if (reads2 === 2) throw new Error('second-proto-throw');
      return {};
    },
    configurable: true,
  });
  function Sub2() {}
  try { util.inherits(Sub2, superCtor2); } catch (e) {
    console.log('inherits 2nd read throw:', reads2, e.message, Sub2.super_ === superCtor2);
  }

  // First read returns undefined, second read throws (must propagate second-read throw).
  let reads3 = 0;
  const superCtor3 = {};
  Object.defineProperty(superCtor3, 'prototype', {
    get() {
      reads3++;
      if (reads3 === 2) throw new Error('undef-second-throw');
      return undefined;
    },
    configurable: true,
  });
  function Sub3() {}
  try { util.inherits(Sub3, superCtor3); } catch (e) {
    console.log('inherits undef 2nd throw:', reads3, e.message);
  }
}

// 5. shouldColorize: reads stream.getColorDepth twice and uses JS `> 2` (BigInt works!).
{
  let reads = 0;
  const s1 = {
    isTTY: true,
    write() {},
    on() {},
    get getColorDepth() {
      reads++;
      return reads === 1 ? () => 4 : () => 1;
    },
  };
  console.log('colorize 2nd getter:', reads, JSON.stringify(util.styleText('red', 'x', { stream: s1 })), reads);

  const sBigTrue = { isTTY: true, write() {}, on() {}, getColorDepth() { return 4n; } };
  const sBigFalse = { isTTY: true, write() {}, on() {}, getColorDepth() { return 2n; } };
  console.log('colorize bigint:', JSON.stringify(util.styleText('red', 'x', { stream: sBigTrue })), JSON.stringify(util.styleText('red', 'x', { stream: sBigFalse })));
}

// 6. util.inspect Error with lone surrogate in stack must not mistake internal sentinel hex for message/name.
{
  const e1 = new Error('d800');
  e1.stack = 'Error: \ud800\n    at foo (x.js:1:1)';
  Object.defineProperty(e1, 'message', { value: 'd800', enumerable: true, configurable: true, writable: true });
  Object.defineProperty(e1, 'name', { value: 'd800', enumerable: true, configurable: true, writable: true });
  console.log('inspect err lone hex:', hexCodes(util.inspect(e1)));

  const e2 = new Error('\ud800');
  e2.stack = 'Error: \ud800\n    at foo (x.js:1:1)';
  Object.defineProperty(e2, 'message', { value: '\ud800', enumerable: true, configurable: true, writable: true });
  console.log('inspect err lone real:', hexCodes(util.inspect(e2)));

  // Linear-time KMP check: long repeated-prefix miss with one lone surrogate in stack.
  const e3 = new Error('a'.repeat(4000) + 'b');
  e3.stack = 'Error: \ud800' + 'a'.repeat(16000) + '\n    at foo (x.js:1:1)';
  Object.defineProperty(e3, 'message', { value: e3.message, enumerable: true, configurable: true, writable: true });
  const insp3 = util.inspect(e3);
  console.log('inspect err lone long miss:', insp3.includes("message: '"), insp3.length);

  // UTF-16 16384-unit chunk boundary: lone high surrogate followed by valid surrogate pair must
  // not split the valid pair in util.inspect, console formatting, or constructor/tag matching.
  const boundaryTail = 'a'.repeat(16383) + '\ud801\ud83d\ude00';
  const customBoundary = { [util.inspect.custom]() { return boundaryTail; } };
  const inspectedBoundary = util.inspect(customBoundary);
  const formattedBoundary = util.format('%O', customBoundary);
  console.log('inspect chunk boundary:', hexCodes(inspectedBoundary.slice(-5)), formattedBoundary.endsWith('\ud83d\ude00'));
  const ctorName = 'a'.repeat(16383) + '\ud801\ud83d\ude00';
  const Ctor = Object.defineProperty(function () {}, 'name', { value: ctorName });
  const tagged = Object.create(Ctor.prototype);
  Object.defineProperty(tagged, Symbol.toStringTag, { value: 'ns.' + ctorName });
  const tagOut = util.inspect(tagged);
  console.log('inspect chunk boundary tag:', tagOut.length, tagOut.startsWith('ns.'), hexCodes(tagOut.slice(-8)));

  // Large UTF-16 & Latin-1 styleText with and without interior close matches ['style'] identically.
  const widePlain = '\u2603'.repeat(6000);
  const wideNested = '\u2603'.repeat(5000) + '\x1b[39m' + '\u2603'.repeat(5000);
  const latinPlain = 'a'.repeat(6000);
  const latinNested = 'a'.repeat(5000) + '\x1b[22m' + 'b'.repeat(5000);
  console.log('styleText large eq:',
    util.styleText('red', widePlain, { validateStream: false }) === util.styleText(['red'], widePlain, { validateStream: false }),
    util.styleText('red', wideNested, { validateStream: false }) === util.styleText(['red'], wideNested, { validateStream: false }),
    util.styleText('bold', latinPlain, { validateStream: false }) === util.styleText(['bold'], latinPlain, { validateStream: false }),
    util.styleText('bold', latinNested, { validateStream: false }) === util.styleText(['bold'], latinNested, { validateStream: false }),
  );

  // Scalar styleText slow path wraps format in [format] and iterates via Array.prototype[Symbol.iterator].
  const origIter = Array.prototype[Symbol.iterator];
  try {
    Array.prototype[Symbol.iterator] = function* () {
      if (this.length === 1 && this[0] === 'bogus') yield 'red';
      else yield* origIter.call(this);
    };
    console.log('styleText scalar slow iter:', JSON.stringify(util.styleText('bogus', 'x', { validateStream: false })));
  } finally {
    Array.prototype[Symbol.iterator] = origIter;
  }

  // Revoked array Proxy as format must reject BEFORE reading inspect.colors getter.
  const origColorsDesc = Object.getOwnPropertyDescriptor(util.inspect, 'colors');
  let colorsRead = 0;
  try {
    Object.defineProperty(util.inspect, 'colors', {
      configurable: true,
      get() { colorsRead++; throw new Error('colors-getter-should-not-run'); },
    });
    const { proxy, revoke } = Proxy.revocable(['red'], {});
    revoke();
    let revErr = '';
    try { util.styleText(proxy, 'x', { validateStream: false }); }
    catch (e) { revErr = e.name; }
    console.log('styleText revoked format:', revErr, 'colorsRead:', colorsRead);
  } finally {
    Object.defineProperty(util.inspect, 'colors', origColorsDesc);
  }

  // Periodic escape-tail stack/message must stay O(n) linear time (not quadratic).
  const nPer = 4000;
  const ePer = new Error('d800zzzz' + '\ud800zzzz'.repeat(nPer - 1) + '\ud800');
  ePer.stack = 'Error: ' + '\ud800zzzz'.repeat(2 * nPer) + '\n    at foo (x.js:1:1)';
  Object.defineProperty(ePer, 'message', { value: ePer.message, enumerable: true, configurable: true, writable: true });
  const perOut = util.inspect(ePer);
  console.log('inspect periodic escape-tail:', perOut.includes("message: '"), perOut.length);

  // styleText with null inspect.colors must throw TypeError before coercing key (and close iterator).
  const origColorsDesc2 = Object.getOwnPropertyDescriptor(util.inspect, 'colors');
  try {
    util.inspect.colors = null;
    let toStrCalled = 0;
    let closed = 0;
    const keyObj = { toString() { toStrCalled++; throw new Error('tostr-boom'); } };
    const arrNull = [keyObj];
    arrNull[Symbol.iterator] = function () {
      let done = false;
      return {
        next() { if (done) return { done: true }; done = true; return { value: keyObj, done: false }; },
        return() { closed++; return { done: true }; },
      };
    };
    let errNull = '';
    try { util.styleText(arrNull, 'x', { validateStream: false }); } catch (e) { errNull = e.name; }
    let errNullScalar = '';
    try { util.styleText(keyObj, 'x', { validateStream: false }); } catch (e) { errNullScalar = e.name; }
    console.log('styleText null colors:', errNull, errNullScalar, 'toStrCalled:', toStrCalled, 'closed:', closed);
  } finally {
    Object.defineProperty(util.inspect, 'colors', origColorsDesc2);
  }

  // util.deprecate constructor reads new.target.prototype twice (ordinary entry + Reflect.construct)
  // and does not consume the one-time warning if the first prototype read throws.
  let ctorReads = 0;
  const p1 = { tag: 'p1' }, p2 = { tag: 'p2' };
  const DepCtor = util.deprecate(function Base() {}, 'dep-ctor-reads', 'DEP_CTOR_R1');
  const NT1 = new Proxy(function () {}, {
    get(t, k, r) {
      if (k === 'prototype') { ctorReads++; return ctorReads === 1 ? p1 : p2; }
      return Reflect.get(t, k, r);
    },
  });
  const inst = Reflect.construct(DepCtor, [], NT1);
  console.log('dep ctor reads:', ctorReads, Object.getPrototypeOf(inst).tag);

  let depWarnings = 0;
  const onWarn = (w) => { if (w.code === 'DEP_CTOR_R2') depWarnings++; };
  process.on('warning', onWarn);
  let ctorReads2 = 0;
  const DepCtor2 = util.deprecate(function Base2() {}, 'dep-ctor-throw', 'DEP_CTOR_R2');
  const NT2 = new Proxy(function () {}, {
    get(t, k, r) {
      if (k === 'prototype') { ctorReads2++; throw new Error('proto-boom'); }
      return Reflect.get(t, k, r);
    },
  });
  let ctorErr = '';
  try { Reflect.construct(DepCtor2, [], NT2); } catch (e) { ctorErr = e.message; }
  DepCtor2();

  // Self-revoking new.target proxy returning undefined from `prototype` getter must throw
  // TypeError during GetFunctionRealm before consuming the one-time deprecation warning.
  let depWarnings3 = 0;
  const onWarn3 = (w) => { if (w.code === 'DEP_CTOR_R3') depWarnings3++; };
  process.on('warning', onWarn3);
  const DepCtor3 = util.deprecate(function Base3() {}, 'dep-ctor-revoke', 'DEP_CTOR_R3');
  const rev = Proxy.revocable(function () {}, {
    get(t, k, r) {
      if (k === 'prototype') { rev.revoke(); return undefined; }
      return Reflect.get(t, k, r);
    },
  });
  let revCtorErr = '';
  try { Reflect.construct(DepCtor3, [], rev.proxy); } catch (e) { revCtorErr = e.name; }
  DepCtor3();

  // Colored inspect with null inspect.colors must reject with TypeError before coercing style key.
  const origColorsDesc3 = Object.getOwnPropertyDescriptor(util.inspect, 'colors');
  const origNumStyle = util.inspect.styles.number;
  let stylePrimCalls = 0;
  let inspNullErr = '';
  try {
    util.inspect.colors = null;
    util.inspect.styles.number = { [Symbol.toPrimitive]() { stylePrimCalls++; throw new RangeError('prim-boom'); } };
    try { util.inspect(1, { colors: true }); } catch (e) { inspNullErr = e.name; }
  } finally {
    util.inspect.styles.number = origNumStyle;
    Object.defineProperty(util.inspect, 'colors', origColorsDesc3);
  }
  console.log('inspect null colors:', inspNullErr, 'primCalls:', stylePrimCalls);

  asyncDone.then(async () => {
    await new Promise((r) => setImmediate(r));
    process.off('warning', onWarn);
    process.off('warning', onWarn3);
    console.log('dep ctor throw:', ctorReads2, ctorErr, 'warnings:', depWarnings);
    console.log('dep ctor revoke:', revCtorErr, 'warnings:', depWarnings3);

    // Promisified setTimeout/setImmediate must not depend on mutable Promise.prototype.finally
    // and must clean up their abort listener after settlement.
    const origFinally = Promise.prototype.finally;
    const ac1 = new AbortController();
    const ac2 = new AbortController();
    let removed1 = 0;
    let removed2 = 0;
    const origRem1 = ac1.signal.removeEventListener.bind(ac1.signal);
    const origRem2 = ac2.signal.removeEventListener.bind(ac2.signal);
    ac1.signal.removeEventListener = function (...a) { removed1++; return origRem1(...a); };
    ac2.signal.removeEventListener = function (...a) { removed2++; return origRem2(...a); };
    try {
      Promise.prototype.finally = function () { throw new Error('finally-boom'); };
      const r1 = await util.promisify(setTimeout)(1, 'ok-to', { signal: ac1.signal });
      const r2 = await util.promisify(setImmediate)('ok-im', { signal: ac2.signal });
      console.log('promisify timers no-finally:', r1, r2, 'removed:', removed1, removed2);

      // Throwing removeEventListener rejects returned promise on both expiry and abort (and
      // aborts still clear the timer so cleanup runs only once).
      const acExp = new AbortController();
      const origExpRem = acExp.signal.removeEventListener.bind(acExp.signal);
      let expRemCalls = 0;
      acExp.signal.removeEventListener = function (...a) {
        expRemCalls++;
        origExpRem(...a);
        throw new Error('cleanup-exp-boom');
      };
      let expErr = '';
      try { await util.promisify(setImmediate)('v', { signal: acExp.signal }); }
      catch (e) { expErr = e.message; }

      const acAb = new AbortController();
      const origAbRem = acAb.signal.removeEventListener.bind(acAb.signal);
      let abRemCalls = 0;
      acAb.signal.removeEventListener = function (...a) {
        abRemCalls++;
        origAbRem(...a);
        throw new Error('cleanup-ab-boom');
      };
      const pAb = util.promisify(setTimeout)(20, 'v', { signal: acAb.signal });
      acAb.abort();
      let abErr = '';
      try { await pAb; } catch (e) { abErr = e.message; }
      await util.promisify(setTimeout)(30);

      // Pending thenable timer value settles BEFORE abort listener cleanup runs.
      const order = [];
      const acTh = new AbortController();
      const origThRem = acTh.signal.removeEventListener.bind(acTh.signal);
      acTh.signal.removeEventListener = function (...a) {
        order.push('cleanup');
        return origThRem(...a);
      };
      const thenable = {
        then(res) {
          order.push('then');
          queueMicrotask(() => { order.push('resolve-thenable'); res('th-val'); });
        },
      };
      const thVal = await util.promisify(setImmediate)(thenable, { signal: acTh.signal });
      console.log('promisify timers cleanup:', expErr, expRemCalls, abErr, abRemCalls, thVal, order.join(','));

      // Async cleanup returning a delayed Promise (fulfilling or rejecting) on expiry and abort.
      const asyncLog = [];
      for (const [kind, mode] of [['to', 'ful'], ['to', 'rej'], ['im', 'ful'], ['im', 'rej']]) {
        for (const how of ['exp', 'ab']) {
          const ac = new AbortController();
          const origR = ac.signal.removeEventListener.bind(ac.signal);
          ac.signal.removeEventListener = function (...a) {
            origR(...a);
            return new Promise((res, rej) => {
              setImmediate(() => {
                if (mode === 'ful') res('ignored');
                else rej(new Error(`async-clean-${kind}-${how}`));
              });
            });
          };
          const p = kind === 'to'
            ? util.promisify(setTimeout)(how === 'ab' ? 20 : 1, `val-${kind}`, { signal: ac.signal })
            : util.promisify(setImmediate)(`val-${kind}`, { signal: ac.signal });
          if (how === 'ab') ac.abort();
          try {
            const v = await p;
            asyncLog.push(`${kind}-${how}-${mode}:ok:${v}`);
          } catch (e) {
            asyncLog.push(`${kind}-${how}-${mode}:err:${e.code || e.message}`);
          }
        }
      }
      console.log('promisify timers async cleanup:', asyncLog.join(' '));

      // Fulfilled promise with custom own `then` returned from removeEventListener must be observed.
      const ownThenLog = [];
      for (const kind of ['to', 'im']) {
        for (const how of ['exp', 'ab']) {
          const ac = new AbortController();
          const origR = ac.signal.removeEventListener.bind(ac.signal);
          ac.signal.removeEventListener = function (...a) {
            origR(...a);
            const fp = Promise.resolve('ok');
            fp.then = (_res, rej) => rej(new Error(`own-then-${kind}-${how}`));
            return fp;
          };
          const p = kind === 'to'
            ? util.promisify(setTimeout)(how === 'ab' ? 20 : 1, 'v', { signal: ac.signal })
            : util.promisify(setImmediate)('v', { signal: ac.signal });
          if (how === 'ab') ac.abort();
          try {
            await p;
            ownThenLog.push(`${kind}-${how}:ok`);
          } catch (e) {
            ownThenLog.push(`${kind}-${how}:${e.message}`);
          }
        }
      }
      console.log('promisify timers own-then:', ownThenLog.join(' '));

      // Internal continuation must not read mutable Promise.prototype.then when cleanup returns undefined.
      const origThen = Promise.prototype.then;
      const acPatched = new AbortController();
      let patchedVal = '';
      try {
        const pPatched = util.promisify(setImmediate)('patched-ok', { signal: acPatched.signal });
        Promise.prototype.then = function () { throw new Error('proto-then-boom'); };
        await new Promise((r) => setTimeout(r, 15));
        Promise.prototype.then = origThen;
        patchedVal = await pPatched;
      } finally {
        Promise.prototype.then = origThen;
      }
      console.log('promisify timers patched-then:', patchedVal);

      // Second-reader fixes:
      // 1. debuglog enabled debug function keeps .prototype and is constructible.
      const dlShape = await runWorker(`
        const { parentPort } = require('node:worker_threads');
        const util = require('node:util');
        let dbg;
        const writes = [];
        const origWrite = process.stderr.write;
        process.stderr.write = (s) => { writes.push(String(s)); return true; };
        try {
          const log = util.debuglog('FOO', (f) => { dbg = f; });
          log('hi');
          const d = Object.getOwnPropertyDescriptor(dbg, 'prototype');
          const inst = new dbg('ctor');
          parentPort.postMessage({
            name: dbg.name,
            len: dbg.length,
            keys: Object.getOwnPropertyNames(dbg),
            protoWEC: [d.writable, d.enumerable, d.configurable],
            instOf: inst instanceof dbg,
            protoMatch: Object.getPrototypeOf(inst) === dbg.prototype,
            wroteCount: writes.length,
          });
        } finally {
          process.stderr.write = origWrite;
        }
      `, { env: { NODE_DEBUG: 'FOO' } });
      console.log('debuglog enabled ctor:', JSON.stringify(dlShape));

      // 2. windows_color_depth handles 4+ part os.release() strings (split('.') not splitn(3)).
      const winDepth = await runWorker(`
        const { parentPort } = require('node:worker_threads');
        const tty = require('node:tty');
        const os = require('node:os');
        const origPlat = Object.getOwnPropertyDescriptor(process, 'platform');
        const origRel = os.release;
        Object.defineProperty(process, 'platform', { value: 'win32', configurable: true });
        os.release = () => '10.0.14931.1.2';
        try {
          parentPort.postMessage(tty.WriteStream.prototype.getColorDepth({}));
        } finally {
          os.release = origRel;
          Object.defineProperty(process, 'platform', origPlat);
        }
      `, {});
      console.log('win 4-part color depth:', winDepth);

      // 3. deprecate with omitted options reads Object.prototype.modifyPrototype on a fresh {}.
      {
        const origFn = function f(a, b) {};
        let hits = 0;
        let freshThis = true;
        Object.defineProperty(Object.prototype, 'modifyPrototype', {
          configurable: true,
          get() {
            hits++;
            if (this === Object.prototype || Object.getPrototypeOf(this) !== Object.prototype) {
              freshThis = false;
            }
            return false;
          },
        });
        try {
          const d1 = util.deprecate(origFn, 'm1');
          const d2 = util.deprecate(origFn, 'm2', undefined, undefined);
          console.log(
            'deprecate proto opt:',
            hits,
            freshThis,
            Object.getPrototypeOf(d1) === origFn,
            Object.getPrototypeOf(d2) === origFn,
          );
        } finally {
          delete Object.prototype.modifyPrototype;
        }
      }

      // 4. Worker custom env is case-sensitive for NODE_DEBUG (even on Windows).
      const lowerEnv = await runWorker(`
        const { parentPort } = require('node:worker_threads');
        const util = require('node:util');
        parentPort.postMessage(util.debuglog('foo').enabled);
      `, { env: { node_debug: 'foo' } });
      console.log('worker custom env case:', lowerEnv);

      // 5. Windows os.release() conversion errors must not poison the color-depth cache,
      //    and a custom release object's toString() runs only once once converted.
      const winRecover = await runWorker(`
        const { parentPort } = require('node:worker_threads');
        const tty = require('node:tty');
        const os = require('node:os');
        const origPlat = Object.getOwnPropertyDescriptor(process, 'platform');
        const origRel = os.release;
        Object.defineProperty(process, 'platform', { value: 'win32', configurable: true });
        let calls = 0;
        let tsCalls = 0;
        os.release = () => {
          calls++;
          if (calls === 1) return { toString() { throw new Error('rel-boom'); } };
          if (calls === 2) return null;
          return { toString() { tsCalls++; return '10.0.14931.1.2'; } };
        };
        let e1 = '';
        let e2 = '';
        try { tty.WriteStream.prototype.getColorDepth({}); } catch (e) { e1 = e.message; }
        try { tty.WriteStream.prototype.getColorDepth({}); } catch (e) { e2 = e.name; }
        const d1 = tty.WriteStream.prototype.getColorDepth({});
        const d2 = tty.WriteStream.prototype.getColorDepth({});
        os.release = origRel;
        Object.defineProperty(process, 'platform', origPlat);
        parentPort.postMessage({ e1, e2, d1, d2, calls, tsCalls });
      `, {});
      console.log('win release recover:', JSON.stringify(winRecover));

      // 6. Worker evaluating debuglog .enabled against many failing comma patterns terminates promptly.
      {
        const envPat = ('*' + 'a'.repeat(200) + 'b,').repeat(2000);
        const w = new Worker(`
          const { parentPort } = require('node:worker_threads');
          const util = require('node:util');
          const cat = 'a'.repeat(20000);
          parentPort.postMessage('ready');
          for (let i = 0; i < 1000; i++) util.debuglog(cat).enabled;
        `, { eval: true, env: { NODE_DEBUG: envPat } });
        await new Promise((res, rej) => { w.once('message', res); w.once('error', rej); });
        await new Promise((r) => setTimeout(r, 20));
        const exitCode = await w.terminate();
        console.log('debuglog worker terminate:', exitCode);
      }
    } finally {
      Promise.prototype.finally = origFinally;
    }
  });
}
