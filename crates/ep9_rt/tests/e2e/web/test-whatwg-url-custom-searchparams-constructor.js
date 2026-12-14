// Ported from node v26.14.0 test/parallel/test-whatwg-url-custom-searchparams-constructor.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/). Rows out: none.
// The block of a malformed key that collides (node v26.14.0; not in the copy of node v24.22.1)
// gives the same result in node v24.22.1.
'use strict';

// Tests below are not from WPT.

require('./usp/common');
const assert = require('./usp/assert');

function makeIterableFunc(array) {
  return Object.assign(() => {}, {
    [Symbol.iterator]() {
      return array[Symbol.iterator]();
    }
  });
}

{
  const iterableError = {
    code: 'ERR_ARG_NOT_ITERABLE',
    name: 'TypeError',
    message: 'Query pairs must be iterable'
  };
  const tupleError = {
    code: 'ERR_INVALID_TUPLE',
    name: 'TypeError',
    message: 'Each query pair must be an iterable [name, value] tuple'
  };

  let params;
  params = new URLSearchParams(undefined);
  assert.strictEqual(params.toString(), '');
  // Per WebIDL union resolution, null is coerced to the USVString "null".
  // Refs: https://url.spec.whatwg.org/#interface-urlsearchparams
  params = new URLSearchParams(null);
  assert.strictEqual(params.toString(), 'null=');
  params = new URLSearchParams(false);
  assert.strictEqual(params.toString(), 'false=');
  params = new URLSearchParams(0);
  assert.strictEqual(params.toString(), '0=');
  params = new URLSearchParams(
    makeIterableFunc([['key', 'val'], ['key2', 'val2']])
  );
  assert.strictEqual(params.toString(), 'key=val&key2=val2');
  params = new URLSearchParams(
    makeIterableFunc([['key', 'val'], ['key2', 'val2']].map(makeIterableFunc))
  );
  assert.strictEqual(params.toString(), 'key=val&key2=val2');
  params = new URLSearchParams({ hasOwnProperty: 1 });
  assert.strictEqual(params.get('hasOwnProperty'), '1');
  assert.strictEqual(params.toString(), 'hasOwnProperty=1');
  // A malformed key can collide with a valid key collected before the map
  // exists.
  params = new URLSearchParams({
    'before': '0',
    '\uFFFDx': 'first',
    '\uD835x': 'last',
    'after': '3'
  });
  assert.deepStrictEqual([...params], [
    ['before', '0'],
    ['\uFFFDx', 'last'],
    ['after', '3'],
  ]);
  assert.throws(() => new URLSearchParams([[1]]), tupleError);
  assert.throws(() => new URLSearchParams([[1, 2, 3]]), tupleError);
  assert.throws(() => new URLSearchParams({ [Symbol('test')]: 42 }),
                TypeError);
  assert.throws(() => new URLSearchParams({ [Symbol.iterator]: 42 }),
                iterableError);
  assert.throws(() => new URLSearchParams([{}]), tupleError);
  assert.throws(() => new URLSearchParams(['a']), tupleError);
  assert.throws(() => new URLSearchParams([null]), tupleError);
  assert.throws(() => new URLSearchParams([{ [Symbol.iterator]: 42 }]),
                tupleError);

  assert.throws(() => new URLSearchParams(
    makeIterableFunc([['key', 'val', 'val2']])
  ), tupleError);
}

{
  const obj = {
    toString() { throw new Error('toString'); },
    valueOf() { throw new Error('valueOf'); }
  };
  const sym = Symbol();
  const toStringError = /^Error: toString$/;
  const symbolError = /^TypeError: Cannot convert a Symbol value to a string$/;

  assert.throws(() => new URLSearchParams({ a: obj }), toStringError);
  assert.throws(() => new URLSearchParams([['a', obj]]), toStringError);
  assert.throws(() => new URLSearchParams(sym), symbolError);
  assert.throws(() => new URLSearchParams({ [sym]: 'a' }), symbolError);
  assert.throws(() => new URLSearchParams({ a: sym }), symbolError);
  assert.throws(() => new URLSearchParams([[sym, 'a']]), symbolError);
  assert.throws(() => new URLSearchParams([['a', sym]]), symbolError);
}
