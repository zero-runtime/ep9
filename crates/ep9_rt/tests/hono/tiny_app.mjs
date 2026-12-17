// HONO-SET 71: a small CRUD app on hono/tiny (the PatternRouter): list, read, create, replace,
// remove; a middleware on a wildcard path, a pattern for the id, own 404 and error answers.
import { Hono } from 'hono/tiny';
import { show } from './lib/show.mjs';

const books = new Map([['1', { id: '1', title: 'A' }]]);
const log = [];
const app = new Hono();
app.use('/books/*', async (c, next) => {
  log.push(`${c.req.method} ${c.req.path}`);
  await next();
  c.header('X-Count', String(books.size));
});
app.get('/books', (c) => {
  const word = c.req.query('title');
  return c.json([...books.values()].filter((book) => !word || book.title.includes(word)));
});
app.get('/books/:id{[0-9]+}', (c) => {
  const book = books.get(c.req.param('id'));
  return book ? c.json(book) : c.notFound();
});
app.post('/books', async (c) => {
  const { title } = await c.req.json();
  const id = String(books.size + 1);
  books.set(id, { id, title });
  return c.json(books.get(id), 201, { Location: `/books/${id}` });
});
app.put('/books/:id{[0-9]+}', async (c) => {
  const id = c.req.param('id');
  if (!books.has(id)) return c.notFound();
  books.set(id, { id, ...(await c.req.json()) });
  return c.json(books.get(id));
});
app.delete('/books/:id{[0-9]+}', (c) => (books.delete(c.req.param('id')) ? c.body(null, 204) : c.notFound()));
app.notFound((c) => c.json({ error: 'not found', path: c.req.path }, 404));
app.onError((e, c) => c.json({ error: e.name }, 400));

const send = (method, value) => ({ method, body: typeof value === 'string' ? value : JSON.stringify(value) });
await show(app, '/books');
await show(app, '/books/1');
await show(app, '/books/2');
await show(app, '/books', send('POST', { title: 'B \u00e9' }));
await show(app, '/books', send('POST', '{bad'));
await show(app, '/books/2', send('PUT', { title: 'C', year: 1999 }));
await show(app, '/books/9', send('PUT', { title: 'C' }));
await show(app, '/books?title=C');
await show(app, '/books/1', { method: 'DELETE' });
await show(app, '/books/1', { method: 'DELETE' });
await show(app, '/books/x');
await show(app, '/books');
print('router', app.router.name, log.length, log.slice(0, 4).join(', '));
