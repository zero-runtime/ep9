// stress-every: 5
// One table of header inits for the 3 constructors: values of each type, sequences, records, iterators.
const show = (v) => (typeof v === 'string' ? v : JSON.stringify([...v]));
const t = (name, f) => {
  try { print(name, show(f())); } catch (e) { print(name, e.name, '|', e.message, '|', e.code, e.constructor === TypeError); }
};
const iter = (next) => ({ [Symbol.iterator]: () => ({ next }) });
const table = {
  undefined: undefined, null: null, number: 1, string: 'ab', boolean: true, bigint: 1n, symbol: Symbol('a'),
  function: () => {}, date: new Date(0), wrapper: new String('ab'),
  'no pair': [], pairs: [['A', '1'], ['b', 2], ['a', '3']], 'pair of 1': [['a']], 'pair of 3': [['a', 'b', 'c']],
  'pair of 0': [[]], 'pair is a string': ['ab'], 'pair is a number': [1], 'pair is null': [null], hole: [,],
  'hole in a pair': [[, 'a']], 'nested pair': [[['a'], ['b']]], 'pair is a record': [{ 0: 'a', 1: 'b', length: 2 }],
  Set: new Set([['a', '1']]), Map: new Map([['a', '1'], ['B', 'x']]), 'Map in a Set': new Set([new Set(['b', '2'])]),
  URLSearchParams: new URLSearchParams('a=1&b=2'), Headers: new Headers({ B: '1', a: '2' }),
  'symbol value': [['a', Symbol('v')]], 'symbol name': [[Symbol('v'), 'a']],
  'wide name': [['\u0100', 'a']], 'wide value': [['a', '\u0100']], 'bad name': [['a b', '1']], 'empty name': [['', '1']],
  'bad value': [['a', 'x\ny']], trimmed: [['a', ' \t x \r\n']], 'empty value': [['a', ''], ['b', '1'], ['a', '2']],
  cookies: [['set-cookie', 'a'], ['Set-Cookie', 'b'], ['cookie', '1'], ['cookie', '2']],
  '__proto__': JSON.parse('{"__proto__":"1","a":"2"}'), record: { B: 1, a: null, c: undefined },
  'symbol key': { [Symbol('k')]: '1' },
  'symbol key, not enumerable': Object.defineProperty({ a: '1' }, Symbol('k'), { value: 1, enumerable: false }),
  'record, symbol value': { a: Symbol('z') }, 'record, bad name': { 'a b': '1' }, 'record, wide value': { a: '\u0100' },
  'record, index keys': { 1: 'a', 0: 'b', z: 'c' },
  'iterator null': { [Symbol.iterator]: null, a: '1' }, 'iterator 5': { [Symbol.iterator]: 5, a: '1' },
  'iterator gives undefined': { [Symbol.iterator]: () => undefined, a: '1' },
  'iterator with no next': { [Symbol.iterator]: () => ({}) }, 'iterator gives null': { [Symbol.iterator]: () => null },
  'next gives 5': iter(() => 5), 'next gives undefined': iter(() => undefined),
  'next gives a pair': { [Symbol.iterator]: () => ({ i: 0, next() { return this.i++ ? { done: 1 } : { value: ['q', 'r'] }; } }) },
};
for (const [name, v] of Object.entries(table)) {
  t(`Headers ${name}:`, () => new Headers(v));
  t(`Response ${name}:`, () => new Response(null, { headers: v }).headers);
  t(`Request ${name}:`, () => new Request('http://a/', { headers: v }).headers);
}
const pairs = function* () { yield ['a', '1']; yield new Set(['b', '2']); };
t('generator', () => new Headers(pairs()));
t('generator, its end', () => {
  const g = (function* () { try { yield ['a b', '1']; } finally { print('  end'); } })();
  return new Headers(g);
});
class Pairs extends Array { *[Symbol.iterator]() { yield 's'; yield 't'; } }
t('subclass of Array', () => new Headers([Pairs.from({ length: 2 })]));
class Own extends Headers { get(n) { print('  get'); return super.get(n); } *entries() { print('  entries'); yield ['s', '1']; } }
class Iter extends Headers { *[Symbol.iterator]() { print('  iterator'); yield ['s', '1']; } }
t('subclass, entries', () => new Headers(new Own({ a: '1' })));
t('subclass, iterator', () => new Headers(new Iter({ a: '1' })));
t('subclass, Response', () => new Response(null, { headers: new Iter({ a: '1' }) }).headers);
