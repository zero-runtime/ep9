// HONO-SET 60: hono/logger: the 2 lines of a request, with and without NO_COLOR in the env of
// the app; the query in the path, a redirect, a 404, an error; the default print function is
// console.log. The time is masked as T.
import { Hono } from 'hono';
import { logger } from 'hono/logger';

const mask = (line) => JSON.stringify(line.replace(/ \d[\d,.]*m?s$/, ' T'));
// The colors also depend on this variable of the process.
delete process.env.NO_COLOR;

async function own() {
  const lines = [];
  const app = new Hono();
  app.use(logger((line) => lines.push(line)));
  app.get('/ok', (c) => c.text('ok'));
  app.get('/go', (c) => c.redirect('/ok'));
  app.get('/fail', () => {
    throw new Error('x');
  });
  app.get('/info', (c) => c.body(null, 304));
  app.onError((e, c) => c.text('failed', 500));
  for (const env of [{ NO_COLOR: '1' }, {}, undefined]) {
    for (const path of ['/ok?a=1#f', '/go', '/none', '/fail', '/info']) await app.request(path, {}, env);
    print('env', JSON.stringify(env));
    for (const line of lines) print(mask(line));
    lines.length = 0;
  }
  await app.request('https://h.example:8443/ok', { method: 'POST' }, { NO_COLOR: '' });
  for (const line of lines) print(mask(line));
}

async function standard() {
  const log = console.log;
  console.log = (line) => print('console.log', mask(line));
  const app = new Hono();
  app.use('/on', logger());
  app.get('*', (c) => c.text('x'));
  await app.request('/on', {}, { NO_COLOR: '1' });
  await app.request('/off', {}, { NO_COLOR: '1' });
  console.log = log;
}

await own();
await standard();
