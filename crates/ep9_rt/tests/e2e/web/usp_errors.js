// URLSearchParams errors (map M4 W7 piece P4a USP): node's error codes and texts
// (ERR_INVALID_THIS of every method, the size getter and the iterator's next;
// ERR_MISSING_ARGS; ERR_INVALID_TUPLE; ERR_ARG_NOT_ITERABLE; ERR_INVALID_ARG_TYPE of forEach),
// node's error shape (an own enumerable code, the constructor getter, the toString with the
// code), and the errors of ToString (a symbol, a throwing toString) in the order node reads.
const err = (label, fn) => {
  try {
    fn();
    print(label, 'no throw');
  } catch (e) {
    print(label, '|', e.name, '|', e.code, '|', e.message);
  }
};
const p = URLSearchParams.prototype;
const sp = new URLSearchParams('a=1');

print('-- ERR_INVALID_THIS');
const methods = ['append', 'delete', 'get', 'getAll', 'has', 'set', 'sort', 'entries', 'forEach', 'keys', 'values', 'toString'];
for (const m of methods) {
  for (const self of [undefined, null, {}, 1, 'a=1', Object.create(p)]) {
    err(`${m} ${self === undefined ? 'undefined' : typeof self === 'object' && self !== null ? (Object.getPrototypeOf(self) === p ? 'proto' : 'object') : String(self)}`,
      () => p[m].call(self, 'a', 'b'));
  }
}
const size = Object.getOwnPropertyDescriptor(p, 'size').get;
for (const self of [undefined, {}, p]) err('size', () => size.call(self));
const next = Object.getPrototypeOf(sp.keys()).next;
for (const self of [undefined, null, {}, sp, Object.getPrototypeOf(sp.keys())]) err('next', () => next.call(self));
// The brand check runs before the argument checks.
err('append no args, bad this', () => p.append.call({}));

print('-- ERR_MISSING_ARGS');
err('append()', () => sp.append());
err('append(a)', () => sp.append('a'));
err('set(a)', () => sp.set('a'));
err('delete()', () => sp.delete());
err('get()', () => sp.get());
err('getAll()', () => sp.getAll());
err('has()', () => sp.has());
print('undefined is an argument:', sp.get(undefined), sp.has(undefined), sp.append(undefined, undefined), sp.get('undefined'));

print('-- ERR_INVALID_TUPLE and ERR_ARG_NOT_ITERABLE');
err('[[1]]', () => new URLSearchParams([[1]]));
err('[[1,2,3]]', () => new URLSearchParams([[1, 2, 3]]));
err('[null]', () => new URLSearchParams([null]));
err('[undefined]', () => new URLSearchParams([undefined]));
err('["ab"]', () => new URLSearchParams(['ab']));
err('[{}]', () => new URLSearchParams([{}]));
err('[{@@iterator: 1}]', () => new URLSearchParams([{ [Symbol.iterator]: 1 }]));
err('[Set(1)]', () => new URLSearchParams([new Set(['only'])]));
err('[Set(3)]', () => new URLSearchParams([new Set(['a', 'b', 'c'])]));
err('{@@iterator: 42}', () => new URLSearchParams({ [Symbol.iterator]: 42 }));
err('{@@iterator: "x"}', () => new URLSearchParams({ [Symbol.iterator]: 'x' }));
err('@@iterator returns 1', () => new URLSearchParams({ [Symbol.iterator]() { return 1; } }));

print('-- ERR_INVALID_ARG_TYPE (forEach)');
class Named {}
for (const cb of [undefined, null, 1, -0, NaN, Infinity, 1n, true, 'abc', 'x'.repeat(40), "it's", Symbol('s'),
  {}, [], new Named(), Object.create(null), Object.assign(Object.create(null), { a: 1 }), { constructor: { name: '' } }]) {
  err(`forEach ${typeof cb}`, () => sp.forEach(cb));
}

print('-- the error shape');
let e;
try { sp.append('a'); } catch (x) { e = x; }
print(e instanceof TypeError, e.constructor === TypeError, Object.getPrototypeOf(e) === TypeError.prototype);
print(Object.prototype.hasOwnProperty.call(e, 'code'), Object.keys(e).join(','), String(e));
print(Object.getOwnPropertyNames(Object.getPrototypeOf(e)).sort().join(','));
const d = Object.getOwnPropertyDescriptor(e, 'message');
print(d.writable, d.enumerable, d.configurable);
let e2;
try { p.get.call(1, 'a'); } catch (x) { e2 = x; }
print(Object.getPrototypeOf(e2) !== Object.getPrototypeOf(e), String(e2));

print('-- ToString errors and their order');
const sym = Symbol('s');
const bad = { toString() { throw new Error('toString'); }, valueOf() { throw new Error('valueOf'); } };
err('new sym', () => new URLSearchParams(sym));
err('append sym', () => sp.append(sym, 'b'));
err('append bad', () => sp.append('a', bad));
err('set bad, bad', () => sp.set({ toString() { throw new Error('first'); } }, { toString() { throw new Error('second'); } }));
err('has value sym', () => sp.has('a', sym));
err('delete value bad', () => sp.delete('a', bad));
err('record value sym', () => new URLSearchParams({ a: sym }));
err('record key sym', () => new URLSearchParams({ [sym]: 'a' }));
err('pair sym', () => new URLSearchParams([['a', sym]]));
print(sp.toString(), 'not changed by the failed calls');
const log = [];
new URLSearchParams([[{ toString() { log.push('n'); return 'n'; } }, { toString() { log.push('v'); return 'v'; } }]]);
sp.set({ toString() { log.push('set n'); return 'x'; } }, { toString() { log.push('set v'); return 'y'; } });
print(log.join(','));
// The iteration and the ToString of a pair are one pass in node: an error in the second pair
// comes after the first pair's ToString calls.
const steps = [];
function* pairs() {
  steps.push('yield 1');
  yield [{ toString() { steps.push('ts 1'); return '1'; } }, '1'];
  steps.push('yield 2');
  yield ['only'];
}
err('pairs', () => new URLSearchParams(pairs()));
print(steps.join(','));
