// node:assert: each compare on many kinds of values, with node's messages.
// node: 24.22.1
// stress-every: 154
'use strict';
const assert = require('node:assert'); const util = require('util');
const t = (l, f) => { try { const r = f(); console.log(l, 'ok', r); return r; } catch (e) { console.log(l, e.name, e.code, JSON.stringify(e.message), String(e.generatedMessage), e.operator, Object.keys(e).join(), String(e.stack).split('\n')[0]); } };
class A { constructor() { this.x = 1; } } class B extends A {}
const err = (E, m) => { const e = new E(m); e.stack = `${e.name}: ${m}\n    at here`; return e; };
const cyc = { a: 1 }; cyc.self = cyc; const cyc2 = { a: 1 }; cyc2.self = cyc2;
const long = Array.from({ length: 60 }, (_, i) => i); const long2 = long.slice(); long2[30] = 'x'; long2[55] = 'y';
const vals = [1, '1', 0, -0, NaN, null, undefined, true, 'a', 'ab', 'a longer string here', 'a longer strinG here', 'multi\nline', 'multi\nlines', {}, [], [1, 2, 3], [1, 2, 4], { a: 1 }, { a: '1' }, { a: 1, b: { c: [1] } }, { a: 1, b: { c: [2] } }, new A(), new B(), new Map([[1, 2]]), new Map([[1, 3]]), new Set([1]), new Set([2]), /a/, /b/, new Date(0), new Date(1), err(Error, 'x'), err(TypeError, 'x'), err(Error, 'y'), () => 1, Symbol.iterator, 10n, cyc, cyc2, Buffer.from('ab'), Buffer.from('ac'), new Uint8Array([97, 98]), long, long2, [,1], [undefined, 1], new Number(1), Object.create(null)];
for (const m of ['equal', 'strictEqual', 'deepEqual', 'deepStrictEqual', 'partialDeepStrictEqual'])
  for (let i = 0; i < vals.length; i++) for (const j of [i + 1]) if (j < vals.length) t(m + ' ' + i + ' ' + j, () => assert[m](vals[i], vals[j]));
