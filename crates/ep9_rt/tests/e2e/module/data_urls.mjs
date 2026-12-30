// stress-every: 5
// Modules in data: URLs, and a module for each query and fragment of a file.
import { fileURLToPath } from 'node:url';
const dir = new URL('.', import.meta.url).href;
const folder = fileURLToPath(dir);
const clean = (s) => String(s).replaceAll('\\\\', '\\').replaceAll(dir, '<url>/').replaceAll(folder, '<dir>/').replaceAll('\\', '/');
const show = (v) => (typeof v === 'object' ? JSON.stringify(v) : String(v));
const attempt = async (specifier, options) => {
  try {
    const ns = await import(specifier, options);
    print(clean(specifier), '->', clean(Object.keys(ns).map((key) => `${key}=${show(ns[key])}`).join()));
  } catch (e) {
    print(clean(specifier), '->', e.name, e.code, clean(e.message).split('\n')[0]);
  }
};
const json = { with: { type: 'json' } };
await attempt('data:text/javascript,export const x = 1');
await attempt('data:text/javascript,export const x = import.meta.url, y = Object.keys(import.meta).join()');
await attempt('data:text/javascript;charset=utf-8,export default "%C3%A9"');
await attempt('data:application/javascript,export default 1');
await attempt('data:TEXT/JavaScript,export default 1');
await attempt(`data:text/javascript;base64,${btoa('export default 7')}`);
await attempt(`data:text/javascript;charset=utf-8;base64,${btoa('export default 8')}`);
await attempt('data:application/json,{"a":1}');
await attempt('data:application/json,{"a":1}', json);
await attempt('data:application/json,{"a":1}');
await attempt('data:text/javascript,1', json);
await attempt('data:text/css,x');
await attempt('data:text/css,x', { with: { type: 'css' } });
await attempt('data:text/css,x', { with: { other: 'css' } });
await attempt('data:text/javascript,1', { with: { type: 'css' } });
await attempt('data:,x');
await attempt('data:x');
await attempt('data:text/javascript');
await attempt('data:text/javascript,%zz');
await attempt('data:text/javascript,export default = 1');
await attempt('data:text/javascript,import "./x.mjs"');
await attempt('data:text/javascript,import "/x.mjs"');
await attempt('data:text/javascript,import "foo"');
await attempt('data:text/javascript,import "%23foo"');
await attempt('data:text/javascript,import fs from "fs"; export default typeof fs.readFileSync');
await attempt('data:text/javascript,import fs from "node:fs"; export default typeof fs.readFileSync');
await attempt(`data:text/javascript,export * from ${JSON.stringify(`${dir}lib/value.js`)}`);
await attempt(`data:text/javascript,export * from ${JSON.stringify(`${dir}lib/not-there.js`)}`.slice(0, -9));
await attempt('data:text/javascript,export default import.meta.resolve("./x")');
await attempt('data:text/javascript,export default import.meta.resolve("fs")');
await attempt('data:text/javascript,export default 1#hash');
await attempt('data:text/javascript,export default typeof require + typeof this');
await attempt('data:text/javascript,import "data:text/javascript,globalThis.q=5"; export default globalThis.q');
await attempt('data:text/javascript,export default (await import("data:text/javascript,export default 6")).default');
await attempt('https://example.com/y.mjs');
await attempt('foo:bar');
const same = 'data:text/javascript,export default {}';
print((await import(same)).default === (await import(same)).default);

// Files: each URL is a module of its own; a CommonJS file runs once.
await attempt('./lib/count.mjs');
await attempt('./lib/count.mjs?a');
await attempt('./lib/count.mjs?b#c');
await attempt('./lib/count.mjs#c');
await attempt(`${dir}lib/count.mjs?a`);
print((await import('./lib/count.mjs?a')) === (await import(`${dir}lib/count.mjs?a`)), (await import('./lib/count.mjs?a')) === (await import('./lib/count.mjs')));
await attempt('./lib/uses_count.mjs?x');
print((await import('./lib/value.js?a')) === (await import('./lib/value.js')), (await import('./lib/value.js?a')).default === (await import('./lib/value.js?b')).default);
await attempt('./lib/data.json?a', json);
print((await import('./lib/data.json?a', json)).default === (await import('./lib/data.json', json)).default);
await attempt('./lib/data.json?a');
await attempt('./lib/typed.ts?a');
await attempt('./lib/not-there.mjs?a');
await attempt('./lib?a');
await attempt('default-as?a');
await attempt('fs?a');
await attempt('./lib/meta.mjs?query=1');
