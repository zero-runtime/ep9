// HONO-SET 19: app.basePath('/api') and app.route('/books', sub).
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const books = new Hono();
books.get('/', (c) => c.json(['a', 'b']));
books.get('/:id', (c) => c.json({ book: c.req.param('id'), path: c.req.path, routePath: c.req.routePath }));
books.post('/', (c) => c.text('created', 201));

const app = new Hono().basePath('/api');
app.get('/health', (c) => c.text('ok'));
app.route('/books', books);

const v2 = new Hono();
v2.get('/', (c) => c.text('v2 root'));
v2.get('/info', (c) => c.text('v2 info'));
const root = new Hono();
root.route('/v2', v2);
root.route('/', app);

for (const path of ['/api/health', '/api/books', '/api/books/7', '/books', '/health']) {
  await show(app, path);
}
await show(app, '/api/books', { method: 'POST' });
for (const path of ['/v2', '/v2/info', '/api/books/9', '/api/health']) {
  await show(root, path);
}
