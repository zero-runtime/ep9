import plugin from '@rolldown/plugin-node-polyfills';
import { createHash } from 'node:crypto';
import { context, hook, step } from './lib.mjs';

// The ids of __dirname and __filename are random: 30 hexadecimal digits.
const fixed = (v) => (typeof v === 'string' && /^[0-9a-f]{20,}$/.test(v) ? `[random ${v.length}]` : v);
const short = (code) => (typeof code === 'string' && code.length > 300 ? [code.length, createHash('sha256').update(code).digest('hex')] : code);
const p = plugin();
await step('the plugin', () => p);
await step('options', () => hook(p, 'options', context(), { input: 'a', transform: { inject: { x: 'y' }, target: 'es2020' } }));
// Every module of node 24, with and without node:, and what the polyfills import from each other.
const names = [...('_http_agent _http_client _http_common _http_incoming _http_outgoing _http_server _stream_duplex ' +
  '_stream_passthrough _stream_readable _stream_transform _stream_wrap _stream_writable _tls_common _tls_wrap assert ' +
  'assert/strict async_hooks buffer child_process cluster console constants crypto dgram diagnostics_channel dns ' +
  'dns/promises domain events fs fs/promises http http2 https inspector inspector/promises module net os path path/posix ' +
  'path/win32 perf_hooks process punycode querystring readline readline/promises repl stream stream/consumers ' +
  'stream/promises stream/web string_decoder sys timers timers/promises tls trace_events tty url util util/types v8 vm ' +
  'wasi worker_threads zlib').split(' '), 'process/', 'util/', 'punycode/',
  '_stream_readable', '_buffer_list', '_inherits', 'buffer-es6', 'global', 'process-es6', 'no-such-module', '', './a', '\0polyfill-node.buffer?commonjs-proxy',
  '\0polyfill-node.__readable-stream/duplex.js', '__http-lib/request'];
const seen = new Set();
async function all(name, importer) {
  const r = await hook(p, 'resolveId', context(), name, importer);
  const id = r?.id ?? r;
  await step(`resolveId ${JSON.stringify(name)} from ${JSON.stringify(importer)}`, () => (r && typeof r === 'object' ? { ...r, id: fixed(r.id) } : fixed(r)));
  if (typeof id !== 'string' || seen.has(id)) return;
  seen.add(id);
  const loaded = await hook(p, 'load', context(), id);
  const code = loaded?.code ?? loaded;
  await step(`load ${JSON.stringify(fixed(id))}`, () => (loaded && typeof loaded === 'object' ? { ...loaded, code: short(code) } : short(loaded)));
  // The polyfills import each other: follow every import.
  for (const [, next] of String(code ?? '').matchAll(/from\s*['"]([^'"]+)['"]/g)) await all(next, id);
}
for (const n of names) {
  await all(n, '/src/a.js');
  if (n !== '') await all(`node:${n}`, '/src/a.js');
}
const based = plugin({ baseDir: '/base', fs: true, crypto: true });
for (const [what, importer] of [['dirname', '/base/x/y.js'], ['filename', '/base/x/y.js'], ['dirname', '/other/z.js'], ['filename', '/base/a b.js']]) {
  await step(`${what} of ${importer}`, async () => {
    const r = await hook(based, 'resolveId', context(), `\0node-polyfills:${what}`, importer);
    return [{ ...r, id: fixed(r.id) }, await hook(based, 'load', context(), r.id)];
  });
}
for (const n of ['fs', 'crypto', 'node:crypto', 'fs/promises']) {
  await step(`with options: ${n}`, async () => {
    const r = await hook(based, 'resolveId', context(), n, '/base/a.js');
    const l = r && await hook(based, 'load', context(), r.id ?? r);
    return [r, short(l?.code ?? l)];
  });
}
