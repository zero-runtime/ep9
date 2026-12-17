// HONO-SET 59: hono/pretty-json: the query name, an own query name, force, space; a response
// that is not JSON, bad JSON, a +json type and a 404 stay as they are or get the new form. The
// middleware cancels the old body (res.body.cancel()).
import { Hono } from 'hono';
import { prettyJSON } from 'hono/pretty-json';
import { show } from './lib/show.mjs';

const app = new Hono();
app.use('/a/*', prettyJSON());
app.use('/b/*', prettyJSON({ space: 4, query: 'p' }));
app.use('/f/*', prettyJSON({ force: true, space: '\t' }));
app.get('/:x/json', (c) => c.json({ a: [1, { b: 2 }], e: {}, l: [], s: 'x' }, 201, { 'X-K': '1' }));
app.get('/:x/text', (c) => c.text('{"a":1}'));
app.get('/:x/bad', (c) => c.body('{bad', 200, { 'Content-Type': 'application/json' }));
app.get('/:x/type', (c) =>
  c.body('{"a":1}', 200, { 'Content-Type': 'application/vnd.api+json; charset=utf-8', 'Content-Length': '7' }),
);
app.get('/:x/null', (c) => c.json(null));
app.get('/:x/plain', () => Response.json([1]));

for (const path of [
  '/a/json',
  '/a/json?pretty',
  '/a/json?pretty=1',
  '/a/json?pretty=',
  '/a/text?pretty',
  '/a/bad?pretty',
  '/a/type?pretty',
  '/a/null?pretty',
  '/a/plain?pretty',
  '/a/none?pretty',
  '/b/json?p',
  '/b/json?pretty',
  '/f/json',
  '/none/json?pretty',
]) {
  await show(app, path);
}
