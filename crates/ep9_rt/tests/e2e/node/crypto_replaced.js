// node:crypto: what a program replaced is used. The functions of the handle of a Hash (on the handle, on its
// prototype), and the properties of a view whose value is converted at each use, so it can change in between.
// node: 24.22.1
// stress-every: 20
'use strict';
const c = require('crypto');
const show = (label, f) => { const log = []; let r; try { r = f(log); } catch (e) { r = `${e.name} ${e.code}: ${e.message}`; } console.log(label, r, log.join()); };
const A = 'a', MD5A = '0cc175b9c0f1b6a831c399e269772661';
const probe = c.createHash('md5'), [kHandle] = Object.getOwnPropertySymbols(probe), proto = Object.getPrototypeOf(probe[kHandle]), { update, digest } = proto;

// Runs `f` while `o[k]` is the property `own`.
const during = (o, k, own, f) => {
  const old = Object.getOwnPropertyDescriptor(o, k);
  Object.defineProperty(o, k, { configurable: true, enumerable: true, ...own });
  try { return f(); } finally { if (old) Object.defineProperty(o, k, old); else delete o[k]; }
};
for (const where of ['handle', 'prototype']) {
  // `f(hash, log)`, while the function `name` of the handle is `own(log, hash)`
  const t = (label, name, own, f) => show(`${where}, ${label}`, (log) => { const x = c.createHash('md5'); return during(where === 'handle' ? x[kHandle] : proto, name, own(log, x), () => f(x, log)); });
  const both = (x) => x.update(A).update(Buffer.from('b')).digest('hex') === c.hash('md5', 'ab');
  t('update that records', 'update', (log, x) => ({ value(...a) { log.push(a.length, this === x[kHandle]); return Reflect.apply(update, this, a); } }), both);
  t('update as a getter', 'update', (log) => ({ get() { log.push('get'); return update; } }), both);
  t('update that says no', 'update', () => ({ value: () => 0 }), (x) => x.update(A));
  t('update that throws', 'update', () => ({ value() { throw new RangeError('mine'); } }), (x) => x.update(A));
  t('update that is none', 'update', () => ({ value: 5 }), (x) => x.update(A));
  t('update that is digest', 'update', () => ({ value: digest }), (x) => x.update(A).digest('hex'));
  t('digest that records', 'digest', (log, x) => ({ value(...a) { log.push(...a, this === x[kHandle]); return Reflect.apply(digest, this, a); } }), (x) => x.update(A).digest('hex') === MD5A);
  t('digest with another value', 'digest', () => ({ value: () => 5 }), (x) => [x.digest('hex'), (() => { try { x.digest(); } catch (e) { return e.code; } })()]);
  t('digest that throws', 'digest', () => ({ value() { throw new RangeError('mine'); } }), (x) => { try { x.digest(); } catch (e) { delete proto.digest; proto.digest = digest; delete x[kHandle].digest; return [e.message, x.digest('hex')]; } });
  t('the first digest as a getter', 'digest', () => ({ get: digest }), (x) => x.digest('hex'));
  t('digest that comes with the text', 'digest', () => ({ value: digest, writable: true }), (x) => x.update(A).digest({ toString() { x[kHandle].digest = () => 'late'; return 'hex'; } }) === MD5A);
  t('_transform', 'update', (log) => ({ value(...a) { log.push(...a); return true; } }), (x, log) => { x._transform(A, 'utf8', (...a) => log.push(a.length)); return x.digest('hex') === MD5A; });
  t('_flush', 'digest', (log) => ({ value(...a) { log.push(a.length); return 'mine'; } }), (x, log) => { x.push = (v) => log.push(v); x._flush(() => log.push('done')); });
  t('a copy', 'digest', () => ({ value: () => 'mine' }), (x) => x.update(A).copy().digest('hex'));
  t('hash()', 'update', () => ({ value() { throw 5; } }), () => c.hash('md5', A) === MD5A);
}
show('no update', () => { delete proto.update; try { return c.createHash('md5').update(A); } finally { proto.update = update; } });
show('the first one again', () => { const x = c.createHash('md5').update(A); return x.digest('hex') === MD5A; });
show('another prototype', () => { const x = c.createHash('md5'); Object.setPrototypeOf(x[kHandle], { update: () => 1, digest: () => 'mine' }); return x.update(A).digest(); });
show('no prototype', () => { const x = c.createHash('md5'); Object.setPrototypeOf(x[kHandle], null); return x.update(A); });
show('an heir of the handle', () => { const x = c.createHash('md5'); x[kHandle] = Object.create(x[kHandle]); return x.update(A); });
show('a proxy of the handle', (log) => { const x = c.createHash('md5'); x[kHandle] = new Proxy(x[kHandle], { get(o, k) { log.push(k); return o[k]; } }); return x.update(A); });

// A value that is the next one of `list` at each conversion; the last one stays.
const turns = (log, name, ...list) => ({ [Symbol.toPrimitive](hint) { log.push(`${name} ${hint}`); return list.length > 1 ? list.shift() : list[0]; } });
const put = (o, k, value) => Object.defineProperty(o, k, { value, configurable: true });
const fills = {
  sync: (b, offset, size) => c.randomFillSync(b, offset, size),
  async: (b, offset, size) => new Promise((ok, no) => c.randomFill(b, offset, size, (e) => e ? no(e) : ok())),
  'no size': (b, offset) => new Promise((ok, no) => c.randomFill(b, offset, (e) => e ? no(e) : ok())),
};
// The bytes of a view of 64 zeros that a fill writes: `[first, end)` of the bytes that are not 0 after one of 5 fills. `change(view, log)` comes before each.
async function range(label, how, change, ...args) {
  let first = 64, end = 0, log, r;
  for (let i = 0; i < 5; i++) {
    const b = new Uint8Array(64); change(b, log = []);
    try { await fills[how](b, ...args.map((a) => typeof a === 'function' ? a(log) : a)); r = 'bytes'; } catch (e) { r = `${e.name} ${e.code}: ${e.message}`; }
    b.forEach((x, k) => { if (x) { first = Math.min(first, k); end = Math.max(end, k + 1); } });
  }
  console.log(`${how}, ${label}:`, r, first < end ? `${first} to ${end}` : 'none', log.join());
}
const SIZE = 'BYTES_PER_ELEMENT', symbol = Symbol('x');
(async () => {
  for (const how of ['sync', 'async']) {
    await range('1, then 2', how, (b, log) => put(b, SIZE, turns(log, 'element', 1, 2)), 1, 20);
    await range('2, then 1', how, (b, log) => put(b, SIZE, turns(log, 'element', 2, 1)), 10, 20);
    await range('no size', how, (b, log) => { put(b, SIZE, turns(log, 'element', 2, 1)); put(b, 'byteLength', turns(log, 'length', 64, 40)); }, 10, undefined);
    await range('the order', how, (b, log) => { for (const [k, v] of [[SIZE, 1], ['byteLength', 64], ['length', 64]]) Object.defineProperty(b, k, { get() { log.push(k); return turns(log, k, v); } }); }, 0, 8);
    await range('a wrong offset', how, (b, log) => { put(b, SIZE, turns(log, 'element', 1)); put(b, 'byteLength', turns(log, 'length', 64)); }, 'a', 8);
    await range('a wrong size', how, (b, log) => { put(b, SIZE, turns(log, 'element', 1)); put(b, 'byteLength', turns(log, 'length', 64)); }, 0, 'a');
    await range('the text of the length', how, (b, log) => put(b, 'byteLength', turns(log, 'length', 64, 64, 'text')), 60, 8);
    await range('a length that shrinks', how, (b, log) => put(b, 'byteLength', turns(log, 'length', 64, 20)), 10, 20);
    for (const v of [2n, symbol, '2', true, null, NaN, 0.5, -1, {}]) await range(`element ${String(v)}`, how, (b) => put(b, SIZE, v), 2, 20);
    for (const v of [64n, symbol, '64', null, 8]) for (const size of [20, undefined]) if (v !== 8 || size) await range(`length ${String(v)}`, how, (b) => put(b, 'byteLength', v), 2, size);
    for (const size of [8, 64]) await range('a BigInt as the 2nd length', how, (b, log) => put(b, 'byteLength', turns(log, 'length', 64, 64n)), 2, size);
    await range('an offset above 2 ** 32', how, (b) => put(b, 'byteLength', NaN), 2 ** 32 + 5, 10);
    // The buffer changes in the last conversion of a number.
    for (const [bytes, more] of [[30, 'fewer'], [100, 'more']]) {
      const b = new Uint8Array(new ArrayBuffer(64, { maxByteLength: 128 })); let n = 0;
      put(b, SIZE, { valueOf() { if (++n === 2) b.buffer.resize(bytes); return 1; } }); await fills[how](b, 2, 20);
      console.log(`${how}, ${more} bytes`, b.length, new Set(b.subarray(2, 22)).size > 1, b.subarray(22).every((x) => x === 0));
    }
  }
  const texts = { [symbol]: 'Symbol(x)' };
  for (const v of [64n, symbol, '64', null, undefined, {}, 20]) for (const from of [2, 2n, '2', (log) => turns(log, 'offset', 2n)]) await range(`length ${typeof v === 'object' ? JSON.stringify(v) : texts[v] ?? String(v)}, offset ${typeof from}`, 'no size', (b) => put(b, 'length', v), from);
  await range('2 conversions', 'no size', (b, log) => put(b, 'length', turns(log, 'length', 64)), (log) => turns(log, 'offset', 2));
  show('getRandomValues', (log) => { const b = new Uint8Array(64); for (const [k, v] of [[SIZE, 1], ['byteLength', 64]]) Object.defineProperty(b, k, { get() { log.push(k); return turns(log, k, v); } }); return new Set(crypto.getRandomValues(b)).size > 1; });
  for (const v of [64n, 70000n, symbol, '70000', '64']) show(`getRandomValues ${String(v)}`, () => { const b = new Uint8Array(64); put(b, 'byteLength', v); return new Set(crypto.getRandomValues(b)).size > 1; });
  // Values that are not converted, and those of the other functions that are.
  const net = require('net');
  for (const f of ['isIP', 'isIPv4', 'isIPv6']) show(f, (log) => net[f](turns(log, 'text', '1.2.3', '::1')));
  for (const args of [[5], [1, 5]]) show('randomInt', (log) => c.randomInt(...args.map((n) => turns(log, 'n', n))));
  show('randomBytes', (log) => c.randomBytes(turns(log, 'size', 5)));
  show('digest', (log) => c.createHash('md5').digest(turns(log, 'text', 'base64', 'hex')));
})();
