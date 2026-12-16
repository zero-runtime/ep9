// HONO-SET 17: hono/quick (SmartRouter of LinearRouter and TrieRouter).
import { Hono } from 'hono/quick';
import { LinearRouter } from 'hono/router/linear-router';
import { show } from './lib/show.mjs';

for (const [label, app] of [['quick', new Hono()], ['linear', new Hono({ router: new LinearRouter() })]]) {
  app.get('/', (c) => c.text(`${label} root`));
  app.get('/user/:name', (c) => c.text(`${label} ${c.req.param('name')}`));
  app.get('/user/:name/:tab?', (c) => c.json({ label, ...c.req.param() }));
  app.get('/static/*', (c) => c.text(`${label} static`));
  app.delete('/user/:name', (c) => c.text(`${label} deleted ${c.req.param('name')}`));
  print('router', label);
  for (const path of ['/', '/user/zoe', '/user/zoe/settings', '/static/css/x.css', '/missing']) {
    await show(app, path);
  }
  await show(app, '/user/zoe', { method: 'DELETE' });
  print('chosen', app.router.name);
}
