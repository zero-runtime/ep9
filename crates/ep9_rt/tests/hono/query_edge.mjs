// HONO-SET 29: c.req.query and c.req.queries on unusual query strings: a bad "%", empty names,
// "a[]", "+", a name that starts as another one, "__proto__", "=" in a value, a fragment.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/one', (c) => {
  const one = (name) => c.req.query(name) ?? null;
  return c.json({ a: one('a'), list: one('a[]'), space: one('a b') });
});
app.get('/all', (c) => c.json({ query: c.req.query(), queries: c.req.queries(), a: c.req.queries('a') ?? null }));

const QUERIES = [
  '',
  '?',
  '?a',
  '?a=',
  '?a=%zz&b=%41',
  '?a=%E3%81%82&a=\u3042',
  '?a[]=1&a[]=2',
  '?=x&&a=1&',
  '?aa=0&a=1',
  '?%61=enc',
  '?a+b=plus&a%20b=two',
  '?__proto__=p&constructor=c',
  '?a=x=y=z',
  '?a=1?b=2',
  '?a=1#a=2',
  '?b=1&a=2&b=3',
];
for (const query of QUERIES) {
  await show(app, `/one${query}`);
  await show(app, `/all${query}`);
}
