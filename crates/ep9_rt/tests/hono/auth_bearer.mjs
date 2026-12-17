// HONO-SET 67: hono/bearer-auth with verifyToken, and with token and hashFunction (the default
// hash needs crypto, which ep9_rt does not have yet): no token, a bad form, a wrong token, an
// own prefix and header, own messages, the options that it refuses.
import { bearerAuth } from 'hono/bearer-auth';
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const hashFunction = (text) => `hash ${text}`;
const app = new Hono();
app.use('/verify', bearerAuth({ verifyToken: async (token, c) => token === 'good' && c.req.method === 'GET', realm: 'r"1' }));
app.use(
  '/list',
  bearerAuth({
    token: ['t1', 't2'],
    hashFunction,
    invalidToken: { message: { error: 1 }, wwwAuthenticateHeader: { error: 'x', scope: 'y' } },
  }),
);
app.use(
  '/key',
  bearerAuth({
    token: 'k',
    prefix: '',
    headerName: 'X-Key',
    hashFunction,
    noAuthenticationHeader: { message: () => 'no key', wwwAuthenticateHeader: (c) => `own ${c.req.path}` },
    invalidToken: { message: () => new Response('own response', { status: 403, headers: { 'X-Own': '1' } }) },
  }),
);
app.get('/:x', (c) => c.text('in'));

const auth = (value) => ({ headers: { Authorization: value } });
for (const path of ['/verify', '/list']) {
  await show(app, path);
  for (const value of ['Bearer good', 'Bearer t2', 'bearer good', 'BEARER  t1', 'Basic x', 'Bearer', 'Bearer a b']) {
    print('header', value);
    await show(app, path, auth(value));
  }
}
await show(app, '/key');
await show(app, '/key', { headers: { 'X-Key': 'k' } });
await show(app, '/key', { headers: { 'X-Key': 'wrong' } });
await show(app, '/key', auth('Bearer k'));
await show(app, '/open');
try {
  bearerAuth({});
} catch (e) {
  print(e.name, e.message);
}
