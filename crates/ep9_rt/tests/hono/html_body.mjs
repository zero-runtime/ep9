// HONO-SET 39: c.html of a string and of a promise; the html and raw helpers: the escape of
// values, lists, values that print nothing, async parts; c.setRenderer and c.render.
import { Hono } from 'hono';
import { html, raw } from 'hono/html';
import { show } from './lib/show.mjs';

const app = new Hono();
const item = (value) => html`<li>${value}</li>`;
app.get('/string', (c) => c.html('<b>x</b>'));
app.get('/promise', (c) => c.html(Promise.resolve('<i>p</i>'), 201, { 'X-P': '1' }));
app.get('/escape', (c) => c.html(html`<p title="${'a"b\'c'}">${'<script>&</script>'}</p>`));
app.get('/list', (c) => c.html(html`<ul>${['<1>', 'b&b', 3, [4, ['5']]].map(item)}</ul>`));
app.get('/nothing', (c) => c.html(html`[${null}${undefined}${true}${false}${0}${''}]`));
app.get('/raw', (c) => c.html(html`${raw('<hr>')}${'<hr>'}${{ toString: () => '<obj>' }}`));
app.get('/async', (c) =>
  c.html(html`<p>${Promise.resolve('as<ync')}</p>${(async () => item('late'))()}${Promise.resolve(7)}`),
);
app.get('/fail', (c) => c.html(html`<p>${Promise.reject(new RangeError('part'))}</p>`));
app.onError((e, c) => c.html(html`<h1>${e.name}: ${e.message}</h1>`, 500));
app.use('/layout/*', async (c, next) => {
  c.setRenderer((content, head) => c.html(html`<title>${head.title}</title><main>${content}</main>`));
  await next();
});
app.get('/layout/x', (c) => c.render('hi & bye', { title: "T'1" }));
app.get('/plain', (c) => c.render('<em>plain</em>'));

for (const path of [
  '/string',
  '/promise',
  '/escape',
  '/list',
  '/nothing',
  '/raw',
  '/async',
  '/fail',
  '/layout/x',
  '/layout/none',
  '/plain',
]) {
  await show(app, path);
}
const part = html`<b>${'&'}</b>`;
print('value', typeof part, part.isEscaped, String(part), String(raw('<')).length);
