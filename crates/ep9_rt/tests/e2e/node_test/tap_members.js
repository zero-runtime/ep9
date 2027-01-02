// stress-every: 7
'use strict';
// The members of an error in the text of the `tap` reporter: made by getters, deep, with a circle.
const { tap } = require('node:test/reporters');
const { Readable } = require('node:stream');

const made = (n) => ({ n, text: `text ${n}`, list: [n, [n + 1]], when: new Date(n * 1000) });
const cause = new Error('inner');
cause.stack = 'Error: inner\n    at first (a.js:1:1)\n    at second (b.js:2:2)';
Object.assign(cause, { code: 'OWN', lines: 'one\ntwo', none: null, missing: undefined, symbol: Symbol('s'), big: 5n });
for (let i = 0; i < 12; i++) Object.defineProperty(cause, `member${i}`, { enumerable: true, get: () => made(i) });
cause.self = cause;
cause.deep = { a: { b: { c: made(1) } }, f: function f() {}, map: new Map([[1, 2]]) };
const outer = Object.assign(new Error('outer', { cause }), { code: 'ERR_TEST_FAILURE', failureType: 'testCodeFailure' });
const assertion = Object.assign(new Error('not equal'), {
  name: 'AssertionError', code: 'ERR_ASSERTION', expected: made(2), actual: [made(3)], operator: 'deepStrictEqual', stack: '',
});
const data = { name: 'x', nesting: 0, testNumber: 1, file: 'a.js', line: 1, column: 1 };
const event = (error, more) => ({ type: 'test:fail', data: { ...data, ...more, details: { duration_ms: 1, type: 'test', error } } });
(async () => {
  let text = '';
  for await (const part of tap(Readable.from([event(outer), event(assertion, { nesting: 1 }), event('a text'), event()]))) text += part;
  print(text);
})();
