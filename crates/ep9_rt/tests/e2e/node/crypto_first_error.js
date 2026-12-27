// The first error of node:crypto in a program that replaced globals before: the runtime makes the
// error with its own classes and calls nothing of the program.
// node: 24.22.1
// stress-every: 20
'use strict';
const c = require('crypto'), { webcrypto } = c;
const real = { TypeError, RangeError, Symbol, Map, Reflect, Array, Function };
const kept = [[Array, 'isArray'], [Object, 'defineProperty'], [Object, 'setPrototypeOf'], [Object, 'assign'], [String.prototype, 'includes'], [String.prototype, 'startsWith'], [Function.prototype, 'call'], [Function.prototype, 'bind']];
const originals = kept.map(([o, key]) => o[key]);
const { create, getPrototypeOf } = Object, ownKeys = Reflect.ownKeys;
const calls = [
  () => c.createHash(5), () => c.createHash('md5').update(5), () => c.createHash('md5').update('abc', 'hex'),
  () => { const h = c.createHash('md5'); h.digest('hex'); h.digest('hex'); }, () => { const h = c.createHash('md5'); h.digest('hex'); h.update('a'); },
  () => c.hash('md5'), () => c.randomInt(5, 5), () => c.randomInt(1.5), () => c.randomBytes(-1), () => c.randomFillSync(5), () => c.randomUUID(5),
  () => new webcrypto.constructor(),
];
const errors = [], mine = [];
const fake = function() { mine[mine.length] = 'called'; throw 'a class of the program'; };
for (const key in real) globalThis[key] = fake;
for (let i = 0; i < kept.length; i++) kept[i][0][kept[i][1]] = fake;
for (let i = 0; i < calls.length; i++) { try { calls[i](); } catch (e) { errors[i] = e; } }
for (let i = 0; i < kept.length; i++) kept[i][0][kept[i][1]] = originals[i];
for (const key in real) globalThis[key] = real[key];
for (const e of errors) {
  if (!(e instanceof Error)) { console.log('other', e); continue; }
  console.log(String(e), '|', e.code, ownKeys(e).join(), e instanceof TypeError, e instanceof RangeError, e.constructor.name);
}
console.log(mine);
