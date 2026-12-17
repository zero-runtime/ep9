// HONO-SET 3: path parameters: /user/:id, /post/:id/comment/:cid, c.req.param().
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/user/:id', (c) => c.text(`user ${c.req.param('id')}`));
app.get('/post/:id/comment/:cid', (c) => {
  const all = c.req.param();
  return c.json({ id: c.req.param('id'), cid: c.req.param('cid'), keys: Object.keys(all).sort(), all });
});
app.get('/file/:name', (c) => c.text(`file ${c.req.param('name')}`));

for (const path of ['/user/42', '/user/abc', '/post/1/comment/9', '/post/x-y/comment/z_z', '/file/a%20b.txt', '/file/caf%C3%A9', '/user/', '/user/1/extra']) {
  await show(app, path);
}
