// stress-every: 1000
// node: 24.22.1
// The first error of node in a program that put a symbol on Object.prototype and on the async iterators before:
// the runtime finds its own list of the codes, runs no getter and gives nothing to the program.
const { species } = Symbol;
const path = require('path');
const qs = require('querystring');
const caught = (f) => {
  try { f(); } catch (e) { return e; }
  return new Error('no error');
};
const mine = new Array(200).fill(undefined);
const log = [];
const iterators = Object.getPrototypeOf(Object.getPrototypeOf(Object.getPrototypeOf((async function* () {})())));
iterators[species] = mine;
Object.defineProperty(Object.prototype, species, { get() { log.push('get'); return mine; }, set() { log.push('set'); }, configurable: true });
const errors = [() => path.join(1), () => qs.escape('\ud800'), () => path.join(2)].map(caught);
delete iterators[species];
delete Object.prototype[species];
errors.push(caught(() => path.join(3)));
for (const e of errors) console.log(String(e), e.code, Reflect.ownKeys(e).join());
console.log(mine.every((v) => v === undefined), log.length, Object.getPrototypeOf(errors[0]) === Object.getPrototypeOf(errors[3]));
