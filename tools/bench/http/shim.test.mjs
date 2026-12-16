// ep9 code (R40 W4-0): the tests of the JS shim (shim.mjs) on node: the shim check text against
// node's own classes (shim-check.mjs), the 5 cases of b0.mjs against node's classes (check text),
// and the parts of the shim that the check text cannot show (the brand checks, the not-in-shim
// throws, the lazy request headers, install).
//   node --test tools/bench/http/shim.test.mjs      (needs bash scripts/sync-http-bench.sh npm)
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { Headers, Request, Response, ShimBody, install } from './shim.mjs';
import { CASE_IDS } from './cases.mjs';

const here = (f) => fileURLToPath(new URL(f, import.meta.url));
const T = { timeout: 30_000 };
const node = (...args) => {
  const r = spawnSync(process.execPath, args, { encoding: 'utf8', timeout: 25_000, killSignal: 'SIGKILL' });
  assert.equal(r.status, 0, `${args.join(' ')}: exit ${r.status ?? r.signal}: ${r.stderr}`);
  return r.stdout;
};

test('shim-check: the shim prints the text of node native', T, () => {
  const native = node(here('./shim-check.mjs'), 'native');
  const shim = node(here('./shim-check.mjs'), 'shim');
  assert.ok(native.split('\n').length > 40, 'about 40 lines');
  assert.equal(shim, native);
});

test('shim-check: usage exit 2', T, () => {
  const r = spawnSync(process.execPath, [here('./shim-check.mjs'), 'x'], { encoding: 'utf8', timeout: 25_000 });
  assert.equal(r.status, 2);
});

for (const id of CASE_IDS) {
  test(`b0.mjs ${id}: the shim check text is node native's (also --jitless)`, T, () => {
    const native = node(here('./b0.mjs'), id, 'native', 'check');
    assert.match(native, /^status 200\n/);
    assert.equal(node(here('./b0.mjs'), id, 'shim', 'check'), native);
    assert.equal(node('--jitless', here('./b0.mjs'), id, 'shim', 'check'), native);
  });
}

test('b0.mjs: a timed run prints the check text before and after the calls, and the b0 line', T, () => {
  const r = spawnSync(process.execPath, [here('./b0.mjs'), 'HR4', 'shim', '3', '7'], { encoding: 'utf8', timeout: 25_000 });
  assert.equal(r.status, 0, r.stderr);
  const text = node(here('./b0.mjs'), 'HR4', 'native', 'check');
  assert.equal(r.stdout, `${text}b0: after the timed calls\n${text}`);
  // HR4: status 200, content-type application/json (12 + 16), body {"hello":"world"} (17): size 245.
  assert.match(text, /^status 200\ncontent-type: application\/json\n\n\{"hello":"world"\}\n$/);
  assert.match(r.stderr, /^b0 ns=\d+ iters=7 sink=2450 bad=0$/m, '10 calls x size 245');
});

test('b0.mjs: usage exit 2', T, () => {
  for (const args of [[], ['HR1'], ['HR6', 'shim', 'check'], ['HR1', 'jit', 'check'], ['HR1', 'shim', '1'], ['HR1', 'shim', 'x', '1'], ['HR1', 'shim', 'check', '1']]) {
    const r = spawnSync(process.execPath, [here('./b0.mjs'), ...args], { encoding: 'utf8', timeout: 25_000 });
    assert.equal(r.status, 2, `${args.join(' ')}: ${r.stderr}`);
  }
});

test('shim: not in the B0 shim', T, () => {
  const res = new Response('x');
  const req = new Request('http://localhost/', { method: 'POST', body: 'x' });
  for (const f of [() => res.blob(), () => res.formData(), () => req.blob(), () => req.formData(), () => req.signal, () => res.body.getReader()]) {
    assert.throws(f, { name: 'TypeError', message: 'not in the B0 shim' });
  }
  assert.throws(() => new Request('http://localhost/', { signal: {} }), TypeError);
  assert.throws(() => new Response({ getReader() {} }), TypeError);
  assert.throws(() => new Response(new URLSearchParams('a=1')), { name: 'TypeError', message: 'not in the B0 shim' });
  for (const k of ['type', 'redirected', 'url']) assert.equal(k in res, false, `Response.${k} is not in the shim (R40 3.3)`);
});

test('shim: the brand checks', T, () => {
  assert.throws(() => Headers.prototype.get.call({}, 'a'), TypeError);
  assert.throws(() => Object.getOwnPropertyDescriptor(Response.prototype, 'status').get.call({}), TypeError);
  assert.throws(() => Object.getOwnPropertyDescriptor(Request.prototype, 'url').get.call(new Response()), TypeError);
  assert.throws(() => ShimBody.record({}), TypeError);
});

test('shim: lazy request headers, body handles, ok', T, async () => {
  const init = { method: 'POST', body: '{"a":1}', headers: { 'content-type': 'application/json' } };
  const r = new Request('http://localhost/j', init);
  assert.equal(Request.record(r).headers, null, 'no Headers before the first read');
  assert.equal(r.headers.get('content-type'), 'application/json');
  assert.equal(r.headers, r.headers, 'one Headers object');
  assert.ok(r.body instanceof ShimBody);
  assert.deepEqual(await r.json(), { a: 1 });
  assert.equal(r.bodyUsed, true);
  await assert.rejects(r.text(), TypeError);
  const a = new Response('x', { status: 299 });
  assert.equal(a.ok, true);
  assert.equal(new Response(null, { status: 300 }).ok, false);
  const b = new Response(a.body, a);
  assert.equal(b.body, a.body, 'the same handle');
  assert.equal(await b.text(), 'x');
  assert.equal(a.bodyUsed, true, 'the used flag is on the handle');
  assert.equal(Object.prototype.toString.call(new Headers()), '[object Headers]');
});

test('shim: install sets the 3 classes as node does', T, () => {
  const g = {};
  install(g);
  for (const k of ['Headers', 'Request', 'Response']) {
    const d = Object.getOwnPropertyDescriptor(g, k);
    assert.deepEqual([d.writable, d.enumerable, d.configurable], [true, false, true]);
    const n = Object.getOwnPropertyDescriptor(globalThis, k);
    assert.deepEqual([n.writable, n.enumerable, n.configurable], [true, false, true], `node's own ${k}`);
  }
  assert.equal(g.Request, Request);
});
