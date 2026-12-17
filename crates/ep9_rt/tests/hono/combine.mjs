// HONO-SET 49: hono/combine: some (the first one that does not throw), every (all of them),
// except (paths and functions), handlers that return true or false, a response from a handler.
import { Hono } from 'hono';
import { every, except, some } from 'hono/combine';
import { HTTPException } from 'hono/http-exception';
import { show } from './lib/show.mjs';

const key = (want) => async (c, next) => {
  if (c.req.header('X-Key') !== want) throw new HTTPException(401, { message: `no ${want}` });
  await next();
};
const tag = (name) => async (c, next) => {
  await next();
  c.header('X-Tag', name, { append: true });
};

const app = new Hono();
app.use('/some/*', some(key('a'), key('b')));
app.use('/true/*', some(() => false, (c) => c.req.query('ok') === '1'));
app.use('/response/*', some(key('a'), (c) => c.text('from some', 203)));
app.use('/every/*', every(key('a'), tag('1'), tag('2'), () => true));
app.use('/unmet/*', every(key('a'), () => false));
app.use('/except/*', except(['/except/public/*', (c) => c.req.query('skip') === '1'], key('a'), tag('checked')));
app.onError((e, c) => c.text(`${e.name} ${e.message}`, e.status ?? 500));
app.get('*', (c) => c.text(`in ${c.req.path}`));

for (const [path, value] of [
  ['/some/x', 'a'],
  ['/some/x', 'b'],
  ['/some/x', 'z'],
  ['/true/x', ''],
  ['/true/x?ok=1', ''],
  ['/response/x', 'a'],
  ['/response/x', 'z'],
  ['/every/x', 'a'],
  ['/every/x', 'z'],
  ['/unmet/x', 'a'],
  ['/except/x', 'a'],
  ['/except/x', 'z'],
  ['/except/public/1', 'z'],
  ['/except/x?skip=1', 'z'],
]) {
  await show(app, path, { headers: { 'X-Key': value } });
}
