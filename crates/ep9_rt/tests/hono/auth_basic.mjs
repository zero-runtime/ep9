// HONO-SET 68: hono/basic-auth with verifyUser, and with user, password and hashFunction (the
// default hash needs crypto, which ep9_rt does not have yet): more users, ":" in a password, a
// name that is not ASCII, bad credentials, onAuthSuccess, own messages, the options that it
// refuses.
import { basicAuth } from 'hono/basic-auth';
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const hashFunction = (text) => `hash ${text}`;
const app = new Hono();
app.use(
  '/user',
  basicAuth(
    { username: 'u', password: 'p:1', hashFunction, onAuthSuccess: (c, name) => c.set('user', name) },
    { username: 'second', password: 'two' },
  ),
);
app.use(
  '/verify',
  basicAuth({
    verifyUser: (name, password, c) => name === '\u00fc' && password === (c.req.query('p') ?? 'x'),
    realm: 'Z"z',
    invalidUserMessage: { error: 'no' },
  }),
);
app.use('/text', basicAuth({ verifyUser: async () => false, invalidUserMessage: (c) => `not on ${c.req.path}` }));
app.get('/:x', (c) => c.text(`in ${c.get('user') ?? '-'}`));

const basic = (text) => {
  const bytes = new TextEncoder().encode(text);
  return { headers: { Authorization: `Basic ${btoa(String.fromCharCode(...bytes))}` } };
};
for (const text of ['u:p:1', 'u:p', 'second:two', 'second:p:1', 'no colon', ':', '\u00fc:x', '']) {
  print('credentials', JSON.stringify(text));
  for (const path of ['/user', '/verify']) await show(app, path, basic(text));
}
await show(app, '/verify?p=y', basic('\u00fc:y'));
await show(app, '/text', basic('a:b'));
await show(app, '/open');
await show(app, '/user');
for (const value of ['Basic !!!', 'basic dTpwOjE=', 'Basic dTpwOjE', 'Bearer dTpwOjE=', 'Basic /w==']) {
  print('header', value);
  await show(app, '/user', { headers: { Authorization: value } });
}
for (const options of [{}, { username: 'u' }, { username: 'u', password: 1 }]) {
  try {
    basicAuth(options);
  } catch (e) {
    print(e.name, e.message);
  }
}
