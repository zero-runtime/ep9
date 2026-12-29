// stress-every: 11
'use strict';
// Twin test for node:util Rust host-class shapes, descriptors, traps and wrapper edge cases.
const util = require('node:util');
const types = require('node:util/types');
const timersP = require('node:timers/promises');

function flags(d) {
  if (!d) return 'none';
  if ('value' in d) {
    return (d.writable ? 'w' : '-') + (d.enumerable ? 'e' : '-') + (d.configurable ? 'c' : '-');
  }
  return 'A' + (d.get ? 'g' : '-') + (d.set ? 's' : '-') + (d.enumerable ? 'e' : '-') + (d.configurable ? 'c' : '-');
}

function isCtor(f) {
  try {
    Reflect.construct(function () {}, [], f);
    return true;
  } catch (e) {
    return !String(e.message).includes('not a constructor');
  }
}

// 1. Constructibility & descriptor shapes of exports and timer custom promisify.
const checked = [
  '_extend', 'callbackify', 'debug', 'debuglog', 'deprecate', 'format', 'styleText',
  'formatWithOptions', 'inherits', 'inspect', 'isArray', 'isDeepStrictEqual',
  'markPromiseAsHandled', 'promisify', 'stripVTControlCharacters', 'toUSVString', 'parseEnv',
];
for (const k of checked) {
  const f = util[k];
  const pd = Object.getOwnPropertyDescriptor(f, 'prototype');
  console.log('util.' + k, isCtor(f), pd ? flags(pd) : 'no-proto');
}
console.log('types ctor counts:', Object.keys(types).filter((k) => isCtor(types[k])).length, Object.keys(types).length);
for (const [n, fn] of [['setTimeout', setTimeout], ['setImmediate', setImmediate]]) {
  const d = Object.getOwnPropertyDescriptor(fn, util.promisify.custom);
  console.log(n, flags(d), fn[util.promisify.custom] === timersP[n]);
}

// 2. util.deprecate: destructuring order, Proxy prototype double-read, missing length, construct, noDeprecation.
{
  const log = [];
  const opts = { get modifyPrototype() { log.push('opt'); return false; } };
  try { util.deprecate(() => {}, 'm', 123, opts); } catch (e) { log.push(e.code); }
  try { util.deprecate(() => {}, 'm', undefined, null); } catch (e) { log.push(e.name); }
  console.log('deprecate order:', log.join(','));

  let protoReads = 0;
  function Target(x) { this.x = x; }
  const p = new Proxy(Target, {
    get(t, k, r) {
      if (k === 'prototype') protoReads++;
      return Reflect.get(t, k, r);
    },
  });
  const d = util.deprecate(p, 'dep-proxy', 'DEP_PROXY_TEST');
  console.log('deprecate proxy protoReads:', protoReads, d.prototype === Target.prototype, d.length);
  const warnings = [];
  const origEmit = process.emitWarning;
  process.emitWarning = (...a) => warnings.push(a.slice(0, 3));
  try {
    const inst = new d(42);
    console.log('deprecate construct:', inst instanceof Target, inst.x, warnings.length, warnings[0].join('|'));
    // Second call with same code does not warn again.
    new d(43);
    console.log('deprecate once:', warnings.length);
    // ExperimentalWarning uses 3-arg emitWarning(msg, code, ctor).
    const exp = util.deprecate(() => 7, 'exp-msg', 'ExperimentalWarning');
    console.log('deprecate exp:', exp(), warnings[1][0], warnings[1][1], warnings[1][2] === exp);
  } finally {
    process.emitWarning = origEmit;
  }

  // Missing own length on fn keeps default length 0.
  function noLen(a, b) { return a + b; }
  delete noLen.length;
  const dNoLen = util.deprecate(noLen, 'nl');
  console.log('deprecate noLen:', Object.getOwnPropertyDescriptor(dNoLen, 'length').value);

  // modifyPrototype: false skips setPrototypeOf so non-object fn is accepted at wrap time.
  const dNoProto = util.deprecate(123, 'np', undefined, { modifyPrototype: false });
  console.log('deprecate modifyPrototype=false:', typeof dNoProto, Object.getPrototypeOf(dNoProto) === Function.prototype);
}

// 3. util.promisify: Proxy custom double-read, falsy custom, symbol key order, double-cb, sync-throw-after-cb, DEP0174.
async function testPromisify() {
  let customReads = 0;
  const customFn = async (v) => v * 2;
  const target = new Proxy(function orig() {}, {
    get(t, k, r) {
      if (k === util.promisify.custom) {
        customReads++;
        return customFn;
      }
      return Reflect.get(t, k, r);
    },
  });
  const w1 = util.promisify(target);
  console.log('promisify proxy custom:', customReads, w1 === customFn, await w1(21));

  // Falsy custom is ignored and then overwritten by own descriptors.
  const symUser = Symbol('user');
  function withFalsy(x, cb) { cb(null, x + 1); }
  withFalsy[util.promisify.custom] = false;
  withFalsy[symUser] = 99;
  const w2 = util.promisify(withFalsy);
  const symKeys = Object.getOwnPropertySymbols(w2).map(String);
  console.log('promisify falsy custom:', w2[util.promisify.custom], symKeys.join(','), await w2(5));

  // Custom prototype preserved.
  const customProto = Object.create(Function.prototype);
  customProto.tag = 'ok';
  function withProto(cb) { cb(null, 'p'); }
  Object.setPrototypeOf(withProto, customProto);
  const w3 = util.promisify(withProto);
  console.log('promisify proto:', Object.getPrototypeOf(w3) === customProto, w3.tag, await w3());

  // Double callback and sync throw after callback must not crash or overwrite settled state.
  const wDouble = util.promisify((cb) => {
    cb(null, 'first');
    cb(null, 'second');
    cb(new Error('late'));
    throw new Error('sync-after-cb');
  });
  console.log('promisify double:', await wDouble());

  const wRejectThenThrow = util.promisify((cb) => {
    cb(new Error('first-err'));
    throw new Error('second-err');
  });
  try { await wRejectThenThrow(); } catch (e) { console.log('promisify reject+throw:', e.message); }

  // Returning a Promise triggers DEP0174.
  const origEmit = process.emitWarning;
  const dep = [];
  process.emitWarning = (...a) => dep.push(a.join('|'));
  try {
    const wRetP = util.promisify((cb) => { cb(null, 'ok'); return Promise.resolve(); });
    console.log('promisify DEP0174:', await wRetP(), dep[0]);
  } finally {
    process.emitWarning = origEmit;
  }

  // Multi-arg custom promisify args object (fs.read).
  const fs = require('node:fs');
  const fd = fs.openSync(__filename, 'r');
  try {
    const readP = util.promisify(fs.read);
    const r = await readP(fd, Buffer.alloc(12), 0, 12, 0);
    console.log('promisify fs.read:', Object.keys(r).join(','), r.bytesRead, r.buffer.toString('utf8'));
  } finally {
    fs.closeSync(fd);
  }
}

// 4. util.callbackify: thenables, non-thenable, falsy rejection key order, Proxy descriptor order, replaced nextTick.
function testCallbackify() {
  return new Promise((resolve) => {
    const thenableFn = util.callbackify(function (v) {
      return { then(ok) { ok(this.mul * v); }, mul: 3 };
    });
    const ctx = { tag: 'ctx' };
    thenableFn.call(ctx, 4, function (err, res) {
      console.log('callbackify thenable:', err, res, this === ctx);

      // Non-thenable throws synchronously.
      const bad = util.callbackify(() => 42);
      try { bad(() => {}); } catch (e) { console.log('callbackify non-thenable:', e.name); }

      // Missing own length on original throws TypeError.
      function noL() {}
      delete noL.length;
      try { util.callbackify(noL); } catch (e) { console.log('callbackify noLen:', e.name); }

      // Proxy descriptor trap order.
      const traps = [];
      const pf = new Proxy(async function myA(a, b) { return a + b; }, {
        getOwnPropertyDescriptor(t, k) {
          traps.push(String(k));
          return Reflect.getOwnPropertyDescriptor(t, k);
        },
      });
      const cpf = util.callbackify(pf);
      console.log('callbackify proxy:', traps.join(','), cpf.name, cpf.length);

      // Falsy rejection own key order matches node.
      const falsy = util.callbackify(() => Promise.reject(0));
      falsy((err) => {
        console.log('callbackify falsy keys:', Object.getOwnPropertyNames(err).join(','), err.code, err.reason);
        // Replaced process.nextTick is called.
        const origNT = process.nextTick;
        let ntCalls = 0;
        process.nextTick = (...a) => { ntCalls++; return origNT(...a); };
        const okFn = util.callbackify(async () => 'nt-ok');
        okFn((e, v) => {
          process.nextTick = origNT;
          console.log('callbackify nextTick:', ntCalls, e, v);
          resolve();
        });
      });
    });
  });
}

(async () => {
  await testPromisify();
  await testCallbackify();
})();
