// node:crypto: what a Hash is made of, and what a program can change on it: its own keys, the object of its
// state and the one behind it, subclasses, prototypes, setters, frozen objects, the order of all reads.
// node: 24.22.1
// stress-every: 20
'use strict';
const c = require('crypto');
const t = (label, f) => { try { console.log(label, f()); } catch (e) { console.log(label, `${e.name}: ${e.message}`, e.code, Reflect.ownKeys(e).sort().join()); } };
const attrs = (o, k) => { const d = Object.getOwnPropertyDescriptor(o, k); return ['writable', 'enumerable', 'configurable'].filter((a) => d[a]).join() + ('value' in d ? '' : ' accessor'); };
const A = 'a', MD5A = '0cc175b9c0f1b6a831c399e269772661';

const h = c.createHash('md5');
const Hash = h.constructor, [kHandle, kState] = Object.getOwnPropertySymbols(h);
console.log(h, Reflect.ownKeys(h), Reflect.ownKeys(h).map((k) => attrs(h, k)));
const [kFinalized] = Reflect.ownKeys(h[kState]);
console.log(kFinalized, Object.getPrototypeOf(h[kState]) === Object.prototype, attrs(h[kState], kFinalized));
{
  const handle = h[kHandle], proto = Object.getPrototypeOf(handle);
  console.log(Reflect.ownKeys(handle), Object.isExtensible(handle), Reflect.ownKeys(proto).map((k) => `${k} ${attrs(proto, k)} ${proto[k].name} ${proto[k].length}`));
  console.log(proto.constructor.prototype === proto, Object.getPrototypeOf(proto) === Object.prototype, 'prototype' in proto.update);
  t('another receiver', () => { try { return proto.update.call({}, A); } catch (e) { return `${e.name} ${e.message}`; } });
}
console.log(Reflect.ownKeys(Hash), attrs(Hash, 'prototype'), Hash.name, Hash.length);
for (const k of Reflect.ownKeys(Hash.prototype)) { const f = Hash.prototype[k]; console.log(k, attrs(Hash.prototype, k), f.name, f.length, Reflect.ownKeys(f).join(), attrs(f, 'prototype')); }

// Receivers, new and call.
t('update of {}', () => Hash.prototype.update.call({}, A));
t('update of undefined', () => Hash.prototype.update.call(undefined, A));
t('digest of {}', () => Hash.prototype.digest.call({}));
t('copy of {}', () => Hash.prototype.copy.call({}));
t('no new', () => { const o = {}, r = Hash.call(o, 'md5'); return [r === o, r instanceof Hash, Reflect.ownKeys(o).length]; });
t('new createHash', () => new c.createHash('md5') instanceof Hash);
t('new randomUUID', () => { const o = new c.randomUUID(); return [typeof o, Object.getPrototypeOf(o) === c.randomUUID.prototype]; });
t('new hash', () => Object.getPrototypeOf(new c.hash('md5', A)) === c.hash.prototype);
t('new.target', () => { const f = function() {}; f.prototype = 5; return Object.getPrototypeOf(Reflect.construct(Hash, ['md5'], f)) === Object.prototype; });
class Sub extends Hash {
  #mine = 1;
  constructor(...args) { super(...args); this.count = 0; }
  update(...args) { this.count++; return super.update(...args); }
  get mine() { return this.#mine; }
}
t('subclass', () => { const s = new Sub('md5'); s.update(A); return [Reflect.ownKeys(s).map(String).join(), s.digest('hex') === MD5A, s.count, s.mine, s.copy === Hash.prototype.copy]; });
t('copy of a subclass', () => { const s = new Sub('md5').update(A).copy(); return [s instanceof Sub, s instanceof Hash, s.digest('hex') === MD5A]; });

// Objects that a program changed.
t('more properties', () => { const x = c.createHash('md5'); x.a = 1; x[kHandle].b = 2; x[kState].c = 3; x.update(A); return [x.digest('hex') === MD5A, x[kState][kFinalized]]; });
t('frozen', () => Object.freeze(c.createHash('md5')).update(A).digest('hex') === MD5A);
t('frozen state', () => { const x = c.createHash('md5').update(A); Object.freeze(x[kState]); return x.digest('hex'); });
t('frozen handle', () => { const x = c.createHash('md5'); Object.freeze(x[kHandle]); return x.update(A).update('').digest('hex') === MD5A; });
t('another state', () => { const x = c.createHash('md5'); x[kState] = {}; x.update(A); return [x.digest('hex') === MD5A, x[kState]]; });
t('a state that is done', () => { const x = c.createHash('md5'); x[kState][kFinalized] = 1; return x.update(A); });
t('open again', () => { const x = c.createHash('md5'); x.update(A).digest(); x[kState][kFinalized] = 0; return x.digest('hex') === MD5A; });
t('another handle', () => { const x = c.createHash('md5'); const seen = []; x[kHandle] = { update(...a) { seen.push(a); return 1; }, digest(...a) { return [seen, a]; } }; return x.update(A, 'x').digest('y'); });
t('a handle that is full', () => { const x = c.createHash('md5'); x[kHandle] = { update() { return 0; } }; return x.update(A); });
t('no handle', () => { const x = c.createHash('md5'); x[kHandle] = undefined; try { x.update(A); } catch (e) { return e.name; } });
t('new Hash(handle)', () => new Hash(c.createHash('md5').update(A)[kHandle]).digest('hex') === MD5A);
t('a proxy of a hash', () => { const log = []; const p = new Proxy(c.createHash('md5'), { get(o, k, r) { log.push(String(k)); return Reflect.get(o, k, r); } }); return [p.update(A).digest('hex') === MD5A, log.join()]; });
{
  let log = [];
  Object.defineProperty(Object.prototype, '_options', { set(v) { log.push(v); }, configurable: true });
  const x = c.createHash('md5'), y = c.createHash('md5', 5);
  delete Object.prototype._options;
  console.log('a setter for _options', log, Reflect.ownKeys(x).length, x.update(A).digest('hex') === MD5A, Object.hasOwn(y, '_options'));
}
// (each symbol of a Hash is written as a property too: a setter runs, a property that nobody can write throws)
for (const [name, k] of [['kHandle', kHandle], ['kState', kState]]) {
  for (const o of [Hash.prototype, Object.getPrototypeOf(Hash.prototype), Object.prototype]) t(`a setter for ${name}`, () => {
    const seen = []; Object.defineProperty(o, k, { set(v) { seen.push(typeof v); }, configurable: true });
    try { const x = c.createHash('md5'), y = new Hash('md5'); return [seen.join(), Object.hasOwn(x, k), Object.hasOwn(y, k)]; } finally { delete o[k]; }
  });
  t(`a read-only ${name}`, () => { Object.defineProperty(Hash.prototype, k, { value: 1, configurable: true }); try { return c.createHash('md5'); } finally { delete Hash.prototype[k]; } });
}

// digest(encoding): the handle and its function are read before the encoding becomes a text.
{
  const run = (label, handle, f) => t(label, () => {
    const x = c.createHash('md5').update(A), log = []; if (handle) x[kHandle] = handle(log);
    try { return [x.digest({ toString() { log.push('text'); f?.(x); return 'hex'; } }), log.join()]; } catch (e) { return [e.message, log.join()]; }
  });
  run('the order of digest()', (log) => ({ get digest() { log.push('read'); return (...args) => args.join(); } }));
  run('a handle with no function', () => ({}));
  run('no handle at all', () => null);
  run('another handle in it', undefined, (x) => { x[kHandle] = c.createHash('md5')[kHandle]; });
  run('another function in it', () => ({ digest: () => 'first' }), (x) => { x[kHandle].digest = () => 'second'; });
  run('update in it', undefined, (x) => { x.update('b'); });
}

// copy()
t('copy, length', () => c.createHash('sha256').copy({ outputLength: 16 }));
t('copy', () => { const x = c.createHash('sha256').update(A); const y = x.copy(), z = x.copy({ outputLength: 32 }); y.update('b'); x.update('c'); return [x, y, z].map((v, i) => v.digest('hex') === c.hash('sha256', ['ac', 'ab', 'a'][i])); });
t('copy with many pieces', () => { const x = c.createHash('sha1'); for (let i = 0; i < 9; i++) x.update('\u20ac' + i); const y = x.copy(), z = y.copy(); y.update(Buffer.from('b')); return [x, y, z].map((v) => v.digest('hex').slice(0, 8)); });
t('copy, no options', () => c.createHash('md5').update(A).copy(5)._options);
t('copy, options', () => { const log = []; c.createHash('md5').copy(new Proxy({}, { get(o, k) { log.push(String(k)); } })); return log; });
t('copy after digest', () => { const x = c.createHash('md5'); x.digest(); return x.copy(); });
t('copy of a read handle', () => { const x = c.createHash('md5').update(A); x[kHandle].digest(); const y = x.copy(); return [x.digest('hex') === MD5A, y[kState][kFinalized], y.copy() instanceof Hash, y.digest()]; });

// The order of all reads.
const seen = (f) => { const log = []; const o = new Proxy({}, { get(x, k) { log.push(String(k)); } }); try { f(o); } catch (e) { log.push(e.message); } return log.join(); };
t('options', () => seen((o) => c.createHash('md5', o)));
t('options, no such hash', () => seen((o) => c.createHash('nope', o)));
t('options of hash', () => seen((o) => c.hash('md5', A, o)));
for (const options of [null, 'x', 5, true, function() {}, []]) t('options', () => c.createHash('md5', options)._options === options);
for (const n of [0, -0, 16, 17, 1.5, -1, 2 ** 32, 'a', null]) { t(`length ${n}`, () => c.createHash('md5', { outputLength: n }).digest('hex')); t(`length ${n}`, () => c.hash('md5', A, { outputLength: n })); }
for (const v of [5, null, 'a', '', 'a\0', new Uint8Array(2), new Uint8Array(0)]) {
  t('functionName', () => c.createHash('md5', { functionName: v })); t('customization', () => c.createHash('md5', { customization: v }));
  t('customization', () => c.hash('md5', A, { customization: v }));
}
{
  const x = c.createHash('md5').update(A);
  t('digest(Symbol)', () => x.digest(Symbol('x')));
  t('digest after it', () => x.digest({ toString() { return 'HEX'; } }) === MD5A);
}

// Encodings of update() and digest().
const ENC = ['utf8', 'UTF-8', 'latin1', 'binary', 'ascii', 'ucs2', 'utf-16LE', 'base64', 'base64url', 'hex', 'HEX', 'buffer', 'none', '', null, 0, 5, ['hex'], {}];
for (const e of ENC) t(`update(s, ${String(e)})`, () => ['616\u00e9', '6162', 'YWI=', '\u20ac\ud800'].map((s) => c.createHash('md5').update(s, e).digest('hex').slice(0, 8)).join());
for (const e of [...ENC, undefined, true]) t(`digest(${String(e)})`, () => c.createHash('md5').update(A).digest(e));
for (const e of [new String('hex'), Symbol('hex'), { length: 3, toString: () => 'hex' }, { length: 4, toString: () => 'hex' }, 'hex', 'Hex']) t('odd hex', () => c.createHash('md5').update('abc', e).digest('hex').slice(0, 8));
t('the reads of an encoding', () => { const log = []; const e = new Proxy({}, { get(o, k) { log.push(String(k)); return k === 'length' ? 3 : k === Symbol.toPrimitive ? () => 'hex' : undefined; } }); c.createHash('md5').update('ab', e); return log; });
// (node decodes with no call of a function that a program can replace)
const AB = [['6162', 'hex'], ['YWI=', 'base64'], ['YWI', 'base64url'], ['ab', 'latin1'], ['ab', 'ascii'], ['\u6261', 'ucs2']], same = () => AB.map(([s, e]) => c.createHash('md5').update(s, e).digest('hex') === c.hash('md5', 'ab')).join();
t('a Buffer.from of the program', () => { const { from } = Buffer; Buffer.from = () => 'no'; try { return same(); } finally { Buffer.from = from; } });
t('a Buffer of the program', () => { const m = require('buffer'), old = m.Buffer; m.Buffer = { from() { return 5; } }; try { return same(); } finally { m.Buffer = old; } });
t('many decoded pieces', () => { const x = c.createHash('sha1'); for (let i = 0; i < 1030; i++) x.update(...AB[i % 6]); const y = x.copy(); return [x, y.update('YWI', 'base64')].map((v, i) => v.digest('hex') === c.hash('sha1', 'ab'.repeat(1030 + i))); });
t('pieces up to the limits', () => [[2 ** 20 - 1, 1, 1], [2 ** 20, 1], [2 ** 20 + 1, 1], [1, 2 ** 20], [128], [129], [2 ** 21, 3, 2 ** 21], Array(1023).fill(2), Array(1024).fill(2), Array(1025).fill(1025), Array(2050).fill(1)].map((list) => {
  const x = c.createHash('md5'); let n = 0; for (const k of list) { x.update('a'.repeat(k)); n += k; }
  const y = x.copy(); x.update('b'); return [x.digest('hex') === c.hash('md5', 'a'.repeat(n) + 'b'), y.digest('hex') === c.hash('md5', 'a'.repeat(n))].join();
}).join(' '));
t('long decoded pieces in turn', () => [4095, 4096, 4097, 8193].map((n) => { const x = c.createHash('sha1').update(A); x.update('62'.repeat(n), 'hex').update('c').update('62'.repeat(n), 'latin1'); const y = x.copy(); x.update('d'); return [x.digest('hex') === c.hash('sha1', `a${'b'.repeat(n)}c${'62'.repeat(n)}d`), y.update('e'.repeat(n), 'ascii').digest('hex') === c.hash('sha1', `a${'b'.repeat(n)}c${'62'.repeat(n)}${'e'.repeat(n)}`)].join(); }).join(' '));
t('a long decoded piece after the end', () => { const x = c.createHash('md5'); x[kHandle].digest(); return x[kHandle].update('62'.repeat(5000), 'hex'); });
t('a long decoded piece', () => { const x = c.createHash('md5').update('61'.repeat(1.1e6), 'hex').update('b'); return x.digest('hex') === c.hash('md5', 'a'.repeat(1.1e6) + 'b'); });
for (const v of [undefined, null, 5, {}, [], new ArrayBuffer(2), Symbol('x')]) t('update', () => c.createHash('md5').update(v));
{
  const x = c.createHash('md5'), view = new Uint8Array(4).fill(97), moved = new Uint8Array(4);
  x.update(view); view.fill(98); structuredClone(moved.buffer, { transfer: [moved.buffer] }); x.update(moved);
  x.update(new DataView(new Uint8Array([99, 100]).buffer, 1)); x.update(new Uint16Array([0x6565])); x.update(new Uint8Array(new SharedArrayBuffer(2)));
  console.log('views', x.digest('hex') === c.hash('md5', 'aaaadee\0\0'));
}

// The stream of a Hash: the methods that it calls, and the prototypes after its first use.
t('_transform', () => { const x = c.createHash('md5'), log = []; const r = x._transform('abc', 'hex', (...a) => log.push(a)); return [r, log, x.digest('hex') === c.hash('md5', Buffer.from('ab'))]; });
t('_flush', () => { const x = c.createHash('md5').update(A), log = []; x.push = (b) => log.push(b.toString('hex') === MD5A); const r = x._flush((...a) => log.push(a)); x._transform('b', 'utf8', (e) => log.push(e.code)); return [r, log, x.digest('hex') === MD5A]; });
for (const callback of [undefined, null, 5, {}]) { t('_transform, no callback', () => c.createHash('md5')._transform(A, 'utf8', callback)); t('_flush, no callback', () => c.createHash('md5')._flush.call({ [kHandle]: c.createHash('md5')[kHandle], push() {} }, callback)); }
t('_transform, no callback for the error', () => c.createHash('md5')._transform.call({ [kHandle]: { update() {} } }, A, 'utf8', 5));
for (const push of [undefined, 5, {}]) t('_flush, no push', () => c.createHash('md5')._flush.call({ [kHandle]: c.createHash('md5')[kHandle], push }, () => {}));
for (const f of [undefined, 5]) { t('a handle with no update', () => c.createHash('md5')._transform.call({ [kHandle]: { update: f } }, A)); t('a handle with no digest', () => c.createHash('md5')._flush.call({ [kHandle]: { digest: f }, push() {} })); }
t('the arguments for a handle', () => { const got = [], handle = { update(...a) { return got.push(a); }, digest(...a) { got.push(a); } }, x = c.createHash('md5'); x[kHandle] = handle; x.push = () => {}; x._transform(A, undefined, () => {}); x._flush(() => {}); x.update(A); x.digest(); return got; });
{
  const x = c.createHash('md5'); x.end('616', 'hex');
  console.log('a stream', x.read().toString('hex') === MD5A);
  const Lazy = Object.getPrototypeOf(Hash), proto = Lazy.prototype, { Transform } = require('stream');
  console.log(Lazy.name, Lazy.length, Object.getPrototypeOf(Lazy) === Transform, Object.getPrototypeOf(proto) === Transform.prototype, Object.getPrototypeOf(Hash.prototype) === proto);
  for (const k of Reflect.ownKeys(proto)) { const d = Object.getOwnPropertyDescriptor(proto, k); console.log(k, attrs(proto, k), JSON.stringify([(d.get ?? d.value).name, d.set?.name])); }
  t('_writableState = 5', () => { const y = c.createHash('md5'); y._writableState = 5; return [attrs(y, '_writableState'), y._writableState, y.update(A).digest('hex') === MD5A]; });
}

// No bytes for a handle whose digest was read are right.
for (const v of ['', new Uint8Array(0), new DataView(new ArrayBuffer(2), 2)]) t('no bytes after _flush', () => { const x = c.createHash('md5').update(A); x._flush.call({ push() {}, [kHandle]: x[kHandle] }, () => {}); return [x.update(v) === x, x.digest('hex') === MD5A]; });
t('no bytes for such a handle', () => { const x = c.createHash('md5'), handle = x[kHandle], log = []; handle.digest(); x._transform('', 'utf8', (...a) => log.push(a.length)); return [handle.update(''), handle.update('zz', 'hex'), handle.update(new Uint8Array(0)), x.copy()[kHandle].update(''), log]; });
t('no bytes after a stream', () => { const x = c.createHash('md5'); x.end(A); return [x.read().toString('hex') === MD5A, x.update('') === x]; });

// Bytes for a handle whose digest was read. (Last: OpenSSL keeps this error, and node shows it in the next one.)
t('the handle itself', () => { const x = h[kHandle]; return [x.update(A), x.digest('hex') === MD5A, x.update('b'), x.digest('hex') === MD5A, h.digest('hex') === MD5A]; });
t('update of such a copy', () => { const x = c.createHash('md5').update(A); x._flush.call({ push() {}, [kHandle]: x[kHandle] }, () => {}); return x.copy().update(A); });
t('open again', () => { const x = c.createHash('md5'); x.update(A).digest(); x[kState][kFinalized] = 0; return x.update(A); });
