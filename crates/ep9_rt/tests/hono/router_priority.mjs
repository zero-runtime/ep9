// HONO-SET 23: the order of the routes is the order of registration, not how exact a path is:
// a static route before and after a parameter and a wildcard, 2 handlers on one path, and a
// handler that calls next(); on 3 routers.
import { Hono } from 'hono';
import { LinearRouter } from 'hono/router/linear-router';
import { RegExpRouter } from 'hono/router/reg-exp-router';
import { TrieRouter } from 'hono/router/trie-router';
import { show } from './lib/show.mjs';

async function paramFirst(router) {
  const app = new Hono({ router });
  app.get('/book/:id', (c) => c.text(`param ${c.req.param('id')}`));
  app.get('/book/new', (c) => c.text('static'));
  for (const path of ['/book/new', '/book/7', '/book']) await show(app, path);
}

async function staticFirst(router) {
  const app = new Hono({ router });
  app.get('/book/new', (c) => c.text('static'));
  app.get('/book/:id', (c) => c.text(`param ${c.req.param('id')}`));
  app.get('/book/*', (c) => c.text('rest'));
  for (const path of ['/book/new', '/book/7', '/book/7/8']) await show(app, path);
}

// On its own, so that the RegExpRouter runs it too.
async function wildcard(router) {
  const app = new Hono({ router });
  app.get('/page/*', (c) => c.text('page wildcard'));
  app.get('/page/one', (c) => c.text('page one'));
  app.get('/w/one', (c) => c.text('w one'));
  app.get('/w/*', (c) => c.text('w wildcard'));
  for (const path of ['/page/one', '/pages', '/w/one', '/w/two']) await show(app, path);
}

async function chain(router) {
  const app = new Hono({ router });
  const order = [];
  app.get('/c', async (c, next) => {
    order.push('1');
    await next();
    order.push('1 end');
  });
  app.get('*', async (c, next) => {
    order.push('star');
    await next();
  });
  app.get('/c', (c) => {
    order.push('2');
    return c.text('second');
  });
  app.get('/c', (c) => {
    order.push('3');
    return c.text('third');
  });
  app.post('/c', (c) => c.text('post'));
  await show(app, '/c');
  await show(app, '/d');
  await show(app, '/c', { method: 'POST' });
  print('order', order.join(','));
}

for (const Router of [RegExpRouter, TrieRouter, LinearRouter]) {
  print('router', new Router().name);
  for (const part of [paramFirst, staticFirst, wildcard, chain]) {
    try {
      await part(new Router());
    } catch (e) {
      // The RegExpRouter refuses a static route and a parameter at one place.
      print(part.name, 'refused', e.constructor.name, e.message);
    }
  }
}
