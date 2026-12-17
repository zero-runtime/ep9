// HONO-SET 41: the values that c.json takes: a Date, NaN, -0, undefined, functions, toJSON, a
// lone surrogate, control characters; a BigInt, a cycle and undefined throw; an own Content-Type.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.onError((e, c) => c.text(`error ${e.name}`, 500));
app.get('/numbers', (c) => c.json([NaN, -Infinity, -0, 1e21, 1e-7, 0.1 + 0.2, 2 ** 53, new Number(3)]));
app.get('/objects', (c) =>
  c.json({
    date: new Date(0),
    missing: undefined,
    run() {},
    list: [undefined, () => 1, Symbol('s'), null],
    nested: { toJSON: (key) => `key ${key}` },
    text: new String('s'),
    map: new Map([[1, 2]]),
    bytes: new Uint8Array([1, 2]),
    [Symbol('hidden')]: 1,
    2: 'two',
    1: 'one',
  }),
);
app.get('/strings', (c) => c.json(['\u2028\u2029', '\u0001\u007f', 'a\ud800b', '\ud83d\ude00', '"\\/\n']));
app.get('/null', (c) => c.json(null));
app.get('/text', (c) => c.json('text'));
app.get('/undefined', (c) => c.json(undefined));
app.get('/function', (c) => c.json(() => 1));
app.get('/bigint', (c) => c.json({ a: 1n }));
app.get('/cycle', (c) => {
  const a = {};
  a.a = a;
  return c.json(a);
});
app.get('/throws', (c) =>
  c.json({
    get x() {
      throw new RangeError('getter');
    },
  }),
);
app.get('/type', (c) => c.json({ a: 1 }, 200, { 'Content-Type': 'application/problem+json' }));
app.get('/headers', (c) => c.json({ a: 1 }, { status: 422, headers: { 'X-J': 'j' } }));

for (const path of [
  '/numbers',
  '/objects',
  '/strings',
  '/null',
  '/text',
  '/undefined',
  '/function',
  '/bigint',
  '/cycle',
  '/throws',
  '/type',
  '/headers',
]) {
  await show(app, path);
}
