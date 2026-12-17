// HONO-SET 28: the options strict and getPath: a slash at the end with strict true and false,
// and a path that the app makes from the host.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

async function slash(strict) {
  const app = new Hono({ strict });
  app.get('/hello', (c) => c.text(`hello ${c.req.path}`));
  app.get('/dir/', (c) => c.text('dir'));
  app.get('/p/:x', (c) => c.text(`p ${c.req.param('x')}`));
  print('strict', strict);
  for (const path of ['/hello', '/hello/', '/hello//', '/dir', '/dir/', '/p/1/', '/p/']) {
    await show(app, path);
  }
}

async function host() {
  const app = new Hono({
    getPath: (request, options) => {
      if (options?.env?.prefix) return `/${options.env.prefix}`;
      return request.url.replace(/^https?:\/([^?]+).*$/, '$1');
    },
  });
  app.get('/www.example.com/hello', (c) => c.text('www'));
  app.get('/api.example.com/hello', (c) => c.text(`api ${c.req.query('q')}`));
  app.get('/env', (c) => c.text('from env'));
  for (const url of [
    'http://www.example.com/hello',
    'https://api.example.com/hello?q=1',
    'http://other.example.com/hello',
  ]) {
    await show(app, url);
  }
  await show(app, 'http://www.example.com/hello', undefined, { prefix: 'env' });
}

await slash(true);
await slash(false);
await host();
