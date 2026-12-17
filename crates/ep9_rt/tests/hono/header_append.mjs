// HONO-SET 35: c.header before and after next(): set, append, undefined removes a header, lists
// as values, the order of Set-Cookie; headers in an init object; bad names and values.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.use('/after/*', async (c, next) => {
  c.header('X-First', 'before');
  await next();
  c.header('X-Late', '1');
  c.header('X-In', 'changed');
  c.header('Content-Type', undefined);
  c.header('X-Gone', undefined);
  c.header('Set-Cookie', 'z=3', { append: true });
});
app.get('/after/x', (c) => {
  c.header('X-In', 'original');
  c.header('X-Gone', 'soon');
  c.header('Set-Cookie', 'a=1', { append: true });
  return c.text('t', 200, { 'Set-Cookie': ['b=2', 'c=3'], 'X-List': ['1', '2'] });
});
app.get('/append', (c) => {
  c.header('X-A', '1', { append: true });
  c.header('x-a', '2', { append: true });
  c.header('X-B', '1', { append: true });
  c.header('X-B', '2');
  c.header('X-C', '1');
  c.header('X-C', undefined);
  return c.body(null);
});
app.get('/init', (c) => c.text('i', { status: 203, headers: { 'X-I': 'i', 'Set-Cookie': 'q=1' } }));
app.get('/object', (c) => {
  c.header('X-H', 'context');
  c.header('Set-Cookie', 'first=1');
  const headers = new Headers([
    ['x-h', 'init'],
    ['set-cookie', 'a=1'],
    ['set-cookie', 'b=2'],
  ]);
  return c.json({ a: 1 }, { status: 201, headers });
});
app.get('/both', (c) => c.body('b', { status: 202, headers: { a: 'init', b: 'init' } }, { b: 'last', c: 'last' }));
app.get('/bad/:n', (c) => {
  const [name, value] = [
    ['bad name', 'x'],
    ['', 'x'],
    ['x', 'a\nb'],
    ['x', '\u3042'],
    ['x', ' \t trimmed '],
  ][Number(c.req.param('n'))];
  try {
    c.header(name, value);
  } catch (e) {
    return c.text(`refused ${e.name}`);
  }
  return c.text('taken');
});

for (const path of ['/after/x', '/after/none', '/append', '/init', '/object', '/both']) await show(app, path);
for (let i = 0; i < 5; i++) await show(app, `/bad/${i}`);
