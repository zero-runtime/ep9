// HONO-SET 73: one app with many parts together: logger, secure headers, cors, groups, bearer
// auth, a session cookie, validators, body-limit, pretty JSON, HTML pages, a mounted app, own
// 404 and error answers, 405.
import { Hono } from 'hono';
import { bearerAuth } from 'hono/bearer-auth';
import { bodyLimit } from 'hono/body-limit';
import { deleteCookie, getCookie, setCookie } from 'hono/cookie';
import { cors } from 'hono/cors';
import { html } from 'hono/html';
import { HTTPException } from 'hono/http-exception';
import { logger } from 'hono/logger';
import { methodNotAllowed } from 'hono/method-not-allowed';
import { mount } from 'hono/mount';
import { prettyJSON } from 'hono/pretty-json';
import { secureHeaders } from 'hono/secure-headers';
import { validator } from 'hono/validator';
import { show } from './lib/show.mjs';

const lines = [];
const tasks = new Map();

const api = new Hono();
api.use(cors({ origin: 'http://ui.example', credentials: true }));
api.use(bearerAuth({ verifyToken: (token, c) => token === c.env.TOKEN }));
api.use(prettyJSON());
api.get('/tasks', (c) => c.json([...tasks.values()]));
api.post(
  '/tasks',
  bodyLimit({ maxSize: 40 }),
  validator('json', (value, c) => {
    if (typeof value.title !== 'string' || value.title === '') return c.json({ error: 'title' }, 422);
    return { title: value.title, done: value.done === true };
  }),
  (c) => {
    const id = tasks.size + 1;
    const task = { id, ...c.req.valid('json') };
    tasks.set(id, task);
    return c.json(task, 201, { Location: `${c.req.path}/${id}` });
  },
);
api.get(
  '/tasks/:id',
  validator('param', ({ id }) => {
    if (!/^\d+$/.test(id)) throw new HTTPException(400, { message: 'bad id' });
    return Number(id);
  }),
  (c) => {
    const task = tasks.get(c.req.valid('param'));
    return task ? c.json(task) : c.notFound();
  },
);

const pages = new Hono();
pages.use(async (c, next) => {
  c.setRenderer((content) => c.html(html`<title>tasks</title><body>${content}</body>`));
  await next();
});
pages.get('/', (c) => c.render(html`<p>${getCookie(c, 'user') ?? 'nobody'}</p>${[...tasks.values()].map((t) => html`<i>${t.title}</i>`)}`));
pages.post('/login/:user', (c) => {
  setCookie(c, 'user', c.req.param('user'), { httpOnly: true, sameSite: 'Strict' });
  return c.redirect('/', 303);
});
pages.post('/logout', (c) => c.text(`bye ${deleteCookie(c, 'user') ?? 'nobody'}`));

const app = new Hono();
app.use(logger((line) => lines.push(line.replace(/ \d+m?s$/, ''))));
app.use(secureHeaders({ crossOriginResourcePolicy: false, originAgentCluster: false, referrerPolicy: 'same-origin' }));
app.use(methodNotAllowed({ app }));
app.route('/api', api);
app.route('/', pages);
app.all('/old/*', mount((request) => new Response(`old ${new URL(request.url).pathname}`)));
app.get('/fail', () => {
  throw new TypeError('broken');
});
app.notFound((c) => c.text(`no page ${c.req.path}`, 404));
app.onError((e, c) => (e instanceof HTTPException ? e.getResponse() : c.json({ error: e.name }, 500)));

const env = { TOKEN: 'demo', NO_COLOR: '1' };
const auth = { Authorization: 'Bearer demo', Origin: 'http://ui.example' };
const post = (value) => {
  const body = JSON.stringify(value);
  const headers = { ...auth, 'Content-Type': 'application/json', 'Content-Length': String(body.length) };
  return { method: 'POST', body, headers };
};
for (const [path, init] of [
  ['/api/tasks', { headers: { Origin: 'http://ui.example' } }],
  ['/api/tasks', { method: 'OPTIONS', headers: { Origin: 'http://ui.example' } }],
  ['/api/tasks', { headers: auth }],
  ['/api/tasks', post({ title: 'write <tests>' })],
  ['/api/tasks', post({ title: '' })],
  ['/api/tasks', post({ title: 'a title that is longer than the limit' })],
  ['/api/tasks', post({ title: 'b', done: true })],
  ['/api/tasks/2?pretty', { headers: auth }],
  ['/api/tasks/x', { headers: auth }],
  ['/api/tasks/9', { headers: auth }],
  ['/', { headers: { Cookie: 'user=ann%20b' } }],
  ['/login/ann', { method: 'POST' }],
  ['/logout', { method: 'POST', headers: { Cookie: 'user=ann' } }],
  ['/old/a/b'],
  ['/fail'],
  ['/login/ann'],
  ['/none'],
]) {
  await show(app, path, init, env);
}
for (const line of lines) print(line);
