// ep9 code (R40 W4-1): the tests of N0 (n0.mjs) with a fake oha (testdata/fake-oha.mjs, on the form
// of testdata/oha-1.17.0.json, a real oha 1.17.0 output) and fake servers
// (testdata/fake-server.mjs): the order and its turn, the oha JSON fields (the deadline class),
// the route check value (the header names), rounds end to end (REFUSED by the body and by the
// header names, FAILED by start, by the oha time limit), the R40 3.7 words (pass, marginal, below,
// fail (FAILED runs), fail (non-2xx), fail (socket errors) on each side, refused, insufficient
// data, void), the headroom words and gate (a headroom run with errors or no answers is FAILED;
// not ok = summary exit 3), the cp0 arithmetic (its row), its host refusal, its refusal of a
// headroom that is not ok and no n for a failed cell, check on the real node server, and the
// usage exits. No timing is read.
//   node --test tools/bench/http/n0.test.mjs      (needs bash scripts/sync-http-bench.sh npm)
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { analyzeRounds, cellWord, checkValue, cmdCheck, cmdHeadroom, cmdRounds, cp0, freePort, headroomWord, hostOf, parseArgs, parseEnv, parseOha, parseRoutes, parseRow, parseServer, rawRequest, rotate, roundSchedule, SCHEMA, summarize, UsageError, VOID_WORD } from './n0.mjs';

const here = (f) => fileURLToPath(new URL(f, import.meta.url));
const T = { timeout: 30_000 };
const tmp = () => mkdtempSync(path.join(tmpdir(), 'n0-test-'));
const FAKE_OHA = here('./testdata/fake-oha.mjs');
const fakeServer = (name, ...opts) => `${name}=${[process.execPath, here('./testdata/fake-server.mjs'), ...opts].join(',')}`;
const base = (cmd, extra) => ({ ...parseArgs([cmd]), oha: FAKE_OHA, clientCpus: 'none', warm: 1, measure: 1, startTimeout: 10, portBase: 3600 + Math.floor(Math.random() * 2000), work: tmp(), ...extra });

test('rotate and roundSchedule: routes turn by one, A B then B A', T, () => {
  assert.deepEqual(rotate(['a', 'b', 'c'], 4), ['b', 'c', 'a']);
  const s = roundSchedule(['r1'], ['HR1', 'HR2'], ['A', 'B'], 2).map((x) => `${x.round}${x.route}${x.server}`);
  assert.deepEqual(s, ['0HR1A', '0HR1B', '0HR2A', '0HR2B', '1HR2B', '1HR2A', '1HR1B', '1HR1A']);
  assert.equal(roundSchedule(['r1', 'r2'], ['HR1'], ['A', 'B'], 10).length, 40);
});

test('the command line pieces', T, () => {
  assert.deepEqual(parseServer('node=/x/node,serve-node.mjs'), { name: 'node', argv: ['/x/node', 'serve-node.mjs'] });
  assert.deepEqual(parseRow('4core=2-5'), { name: '4core', cpus: '2-5' });
  assert.deepEqual(parseRow('mac=none'), { name: 'mac', cpus: 'none' });
  assert.deepEqual(parseEnv(['NODE_ENV=production']), { NODE_ENV: 'production' });
  assert.deepEqual(parseRoutes('HR1,HR5'), ['HR1', 'HR5']);
  for (const [f, v] of [[parseServer, 'x'], [parseRow, '1core=a'], [parseRow, '=2'], [parseEnv, ['X']], [parseRoutes, 'HR6'], [parseRoutes, 'HR1,HR1']]) assert.throws(() => f(v), UsageError);
  assert.equal(parseArgs(['headroom']).rounds, 3);
  assert.equal(parseArgs(['cp0', '--row', '4core']).row1, '4core');
  assert.throws(() => parseArgs(['rounds', '--bogus', '1']), UsageError);
});

test('parseOha: a real oha 1.17.0 JSON; non-2xx, socket errors and the deadline class', T, () => {
  const j = JSON.parse(readFileSync(here('./testdata/oha-1.17.0.json'), 'utf8'));
  const m = parseOha(j);
  assert.ok(m.rps > 0 && m.responses > 0 && m.p50_ms > 0 && m.p99_ms >= m.p50_ms);
  assert.equal(m.non2xx, 0);
  assert.equal(m.socket, 0);
  const k = parseOha({ ...j, statusCodeDistribution: { 200: 10, 404: 2, 503: 1 }, errorDistribution: { 'aborted due to deadline': 7, 'connection reset': 3 } });
  assert.deepEqual([k.responses, k.non2xx, k.deadline, k.socket], [13, 3, 7, 3]);
  assert.throws(() => parseOha({}), /no summary.requestsPerSec/);
});

test('rawRequest: Content-Length and chunked answers', T, async () => {
  const http = await import('node:http');
  const srv = http.createServer((req, res) => {
    if (req.url === '/c') {
      res.writeHead(200, { 'content-type': 'text/x' });
      res.write('ab');
      res.end('cd');
    } else res.writeHead(201, { 'content-type': 'text/y', 'content-length': '2', 'X-B': '1', 'x-a': '2', 'keep-alive': 'timeout=5' }).end('hi');
  });
  await new Promise((r) => srv.listen(0, '127.0.0.1', r));
  const port = srv.address().port;
  try {
    const a = await rawRequest(port, { method: 'GET', path: '/c', body: null }, 5000);
    assert.deepEqual([a.status, a.contentType, a.body.toString()], [200, 'text/x', 'abcd']);
    assert.deepEqual(a.headerNames, ['content-type'], 'date, connection and transfer-encoding are left out');
    const b = await rawRequest(port, { method: 'POST', path: '/', body: '{}', contentType: 'application/json' }, 5000);
    assert.deepEqual([b.status, b.contentType, b.body.toString()], [201, 'text/y', 'hi']);
    assert.deepEqual(b.headerNames, ['content-type', 'x-a', 'x-b'], 'sorted, lower case; content-length and keep-alive are left out');
    assert.equal(checkValue(b), 'status 201; content-type text/y; headers content-type,x-a,x-b; body "hi"');
    assert.ok(b.headerBytes > 20);
  } finally {
    srv.close();
  }
});

test('rounds: end to end with fake servers and a fake oha', T, async () => {
  const o = base('rounds', { server: [fakeServer('A', '--rps=1000'), fakeServer('B', '--rps=1100')], routes: 'HR1,HR4', row: ['r1=none'], rounds: 2, env: ['X_N0_TEST=1'] });
  const out = await cmdRounds(o);
  assert.equal(out.schema, SCHEMA);
  assert.deepEqual(out.refused, {});
  assert.deepEqual(out.failed, []);
  assert.equal(out.samples.length, 8);
  const s = out.samples.find((x) => x.route === 'HR4' && x.server === 'B');
  assert.equal(s.rps, 1100);
  assert.equal(s.responses, 1100);
  const j = JSON.parse(readFileSync(path.join(o.work, `r1-r${s.round + 1}-HR4-B.json`), 'utf8')).fake;
  assert.deepEqual(j, { method: 'POST', body: '{"hello":"world"}', type: 'application/json', path: '/json', wait: true, conns: 100 });
  assert.match(out.expected.HR4, /^status 200; content-type text\/plain; headers content-type; body "fake \/json"$/);
  assert.equal(s.stop, 'SIGTERM');
});

test('rounds: a server on a "bad port" of the Fetch standard (4045) gets its numbers', T, async (t) => {
  // The test port range holds 3659, 4045, 4190, 5060 and 5061; fetch refuses them, oha does not.
  // The fake oha must read such a server (b0-n0chk2 failed once on one).
  if ((await freePort(4045)) !== 4045) return t.skip('port 4045 is in use on this host');
  const out = await cmdRounds(base('rounds', { server: [fakeServer('A'), fakeServer('B')], routes: 'HR1', row: ['r1=none'], rounds: 1, portBase: 4044 }));
  assert.deepEqual(out.failed, []);
  assert.deepEqual(out.samples.map((x) => [x.server, x.port]), [['A', 4045], ['B', 4046]]);
});

test('rounds: REFUSED (route check), FAILED (no /health, oha time limit)', T, async () => {
  const a = await cmdRounds(base('rounds', { server: [fakeServer('A'), fakeServer('B', '--body=other')], routes: 'HR1', row: ['r1=none'], rounds: 2 }));
  assert.deepEqual(Object.keys(a.refused), ['B']);
  assert.match(a.refused.B, /HR1: status 200; content-type text\/plain; headers content-type; body "other \/", want .*"fake \/"/);
  assert.equal(a.samples.filter((x) => x.server === 'B').length, 0);
  // The same status, Content-Type and body with one more header: REFUSED (the header set differs).
  const h = await cmdRounds(base('rounds', { server: [fakeServer('A'), fakeServer('B', '--header=x-extra')], routes: 'HR1', row: ['r1=none'], rounds: 1 }));
  assert.deepEqual(Object.keys(h.refused), ['B']);
  assert.match(h.refused.B, /HR1: status 200; content-type text\/plain; headers content-type,x-extra; body "fake \/", want status 200; content-type text\/plain; headers content-type; body "fake \/"$/);
  const b = await cmdRounds(base('rounds', { server: [fakeServer('A'), fakeServer('B', '--no-health')], routes: 'HR1', row: ['r1=none'], rounds: 1, startTimeout: 1 }));
  assert.equal(b.failed.length, 1);
  assert.match(b.failed[0].why, /no 200 on \/health in 1 s/);
  const c = await cmdRounds(base('rounds', { server: [fakeServer('A', '--oha-hang'), fakeServer('B')], routes: 'HR1', row: ['r1=none'], rounds: 1, ohaSlack: 1 }));
  assert.equal(c.failed.length, 1);
  assert.match(c.failed[0].why, /^oha warm-up: exit time limit/);
});

/** A made-up rounds file: per round, B / A = ratios[round] on each route; A has 1000 req/s in
 * row 1core and 2000 in row 4core (with rows4); failed: the FAILED runs [{ round, server }] of
 * route HR1 in row 1core, which then have no sample. */
function madeUp({ ratios, aExtra = {}, bExtra = {}, refused = {}, failed = [], rows4 = false }) {
  const samples = [];
  const rows = rows4 ? [{ name: '1core', cpus: '2' }, { name: '4core', cpus: '2-5' }] : [{ name: '1core', cpus: '2' }];
  const gone = (round, route, server, row) => row === '1core' && route === 'HR1' && failed.some((x) => x.round === round && x.server === server);
  for (const { name: row } of rows) {
    const base = row === '1core' ? 1000 : 2000;
    ratios.forEach((r, round) => {
      for (const route of ['HR1', 'HR2']) {
        const s = { row, round, route, p50_ms: 0.1 + round / 100, p99_ms: 1, vmhwm_kb: 51200, cpu_s: 10, header_bytes: 100, check_body_bytes: 2, deadline: 0 };
        if (!gone(round, route, 'node', row)) samples.push({ ...s, server: 'node', rps: base, responses: 15000, non2xx: 0, socket: 0, ...aExtra });
        if (!gone(round, route, 'node-aa', row)) samples.push({ ...s, server: 'node-aa', rps: base * r, responses: 15000, non2xx: 0, socket: 0, ...bExtra });
      }
    });
  }
  const failedRuns = failed.map((x) => ({ row: '1core', round: x.round, route: 'HR1', server: x.server, why: 'the server ended (SIGSEGV) during the run' }));
  return { schema: SCHEMA, kind: 'rounds', servers: [{ name: 'node', argv: ['node', 'serve-node.mjs'] }, { name: 'node-aa', argv: ['node', 'serve-node.mjs'] }], routes: ['HR1', 'HR2'], rows, client_cpus: '8-15', conns: 100, warm_s: 10, measure_s: 15, rounds: ratios.length, env: {}, taskset: true, notes: [], expected: {}, refused, failed: failedRuns, samples };
}

const word = (n0) => analyzeRounds(n0, 'node', 'node-aa')[0];

test('summary: the R40 3.7 words', T, () => {
  const up = [1.05, 1.06, 1.04, 1.05, 1.07, 1.05, 1.06, 1.05, 1.04, 1.06];
  assert.equal(word(madeUp({ ratios: up })).word, 'pass');
  assert.equal(word(madeUp({ ratios: up.map((x) => 2 - x) })).word, 'below');
  assert.equal(word(madeUp({ ratios: [0.99, 1.01, 1.0, 1.02, 0.98, 1.0, 1.01, 0.99, 1.0, 1.0] })).word, 'marginal');
  assert.equal(word(madeUp({ ratios: up, bExtra: { non2xx: 1 } })).word, 'fail (non-2xx)');
  assert.equal(word(madeUp({ ratios: up, aExtra: { non2xx: 1 } })).word, 'fail (non-2xx)');
  assert.equal(word(madeUp({ ratios: up, aExtra: { socket: 2 } })).word, 'fail (socket errors)');
  assert.equal(word(madeUp({ ratios: up, bExtra: { socket: 1 } })).word, 'fail (socket errors)');
  assert.equal(word(madeUp({ ratios: up, refused: { 'node-aa': 'x' } })).word, 'refused');
  assert.equal(word(madeUp({ ratios: up.slice(0, 5) })).word, 'insufficient data');
  // FAILED runs (A-A2): B crashed in 4 rounds, 6 paired rounds are left, all above 1.00.
  const fb = word(madeUp({ ratios: up, failed: [6, 7, 8, 9].map((round) => ({ round, server: 'node-aa' })) }));
  assert.deepEqual([fb.word, fb.ratio.n, fb.ratio.side, fb.a.failed, fb.b.failed], ['fail (FAILED runs)', 6, 'above', 0, 4]);
  assert.equal(word(madeUp({ ratios: up, failed: [{ round: 0, server: 'node' }] })).word, 'fail (FAILED runs)');
  const f2 = analyzeRounds(madeUp({ ratios: up, failed: [{ round: 0, server: 'node' }] }), 'node', 'node-aa')[1];
  assert.deepEqual([f2.route, f2.word], ['HR2', 'pass'], 'a FAILED run counts only in its own route');
  // A void cell (B-F2): the IQR is above 5%, so no pass and no below: run again (P10).
  const v = word(madeUp({ ratios: [1.2, 1.5, 1.3, 1.1, 1.6, 1.25, 1.4, 1.15, 1.35, 1.45] }));
  assert.deepEqual([v.word, v.void, v.ratio.side], [VOID_WORD, true, 'above']);
  assert.equal(word(madeUp({ ratios: [1.2, 1.5, 1.3, 1.1, 1.6, 1.25, 1.4, 1.15, 1.35, 1.45], bExtra: { socket: 1 } })).word, 'fail (socket errors)', 'a fail word comes before void');
  assert.equal(cellWord({ refused: false, a: { non2xx: 0, socket: 0 }, b: { non2xx: 0, socket: 0 }, v: { side: 'above' } }), 'pass');
  const c = word(madeUp({ ratios: up }));
  assert.deepEqual([c.a.rps.median, c.a.rps.interval, c.a.vmhwm_kb, c.a.bytes_per_response], [1000, [1000, 1000], 51200, 102]);
  assert.ok(Math.abs(c.a.cpu_s_per_1000 - 10 / 15) < 1e-12 && Math.abs(c.a.cpu_us_per_req - 1e7 / 15000) < 1e-9);
  assert.ok(Math.abs(c.a.p50_ms - 0.14) < 1e-12, 'the p50 of the lower middle round by req/s (all equal: sort is stable, round 4)');
  const s = summarize({ meta: ['host vm1'], n0: madeUp({ ratios: up }), A: 'node', B: 'node-aa' });
  assert.match(s.text, /an A\/A run: the words show the band of the method; information/);
  assert.match(s.text, /1core HR1: A 1000 \[1000-1000\] n=10; B 1050 \[1040-1060\] n=10; B\/A 1\.0500 \[1\.0400-1\.0600\] n=10 iqr [0-9.]+%: pass\n/);
  assert.match(s.text, /non-2xx 0, socket errors 0, deadline 0, FAILED runs 0\n/);
  const sv = summarize({ n0: madeUp({ ratios: [1.2, 1.5, 1.3, 1.1, 1.6, 1.25, 1.4, 1.15, 1.35, 1.45] }), A: 'node', B: 'node-aa' });
  assert.match(sv.text, /iqr 17\.0%: void \(IQR above 5%: the host was not quiet; run again, P10\)\n/, 'no second VOID mark');
  const sf = summarize({ n0: madeUp({ ratios: up, failed: [6, 7, 8, 9].map((round) => ({ round, server: 'node-aa' })) }), A: 'node', B: 'node-aa' });
  assert.match(sf.text, /1core HR1: .* n=6 iqr [0-9.]+%: fail \(FAILED runs\)\n.*FAILED runs 0\n.*FAILED runs 4\n/);
  assert.equal(sf.json.cells[0].word, 'fail (FAILED runs)');
  assert.throws(() => summarize({ n0: madeUp({ ratios: up }), A: 'node', B: 'x' }), UsageError);
});

test('summary: the headroom words and the headroom gate (ok)', T, () => {
  const cells = analyzeRounds(madeUp({ ratios: [1, 1, 1, 1, 1, 1] }), 'node', 'node-aa');
  const hr = (rps, use, failed = []) => ({ schema: SCHEMA, kind: 'headroom', cpus: '2', refused: null, failed, samples: [0, 1, 2].map((round) => ({ round, rps, cpu_use: use })) });
  assert.deepEqual([headroomWord(hr(2500, 0.5), cells).word, headroomWord(hr(2500, 0.5), cells).ok], ['headroom ok (x2.50)', true]);
  const low = headroomWord(hr(1500, 0.5), cells);
  assert.match(low.word, /^HEADROOM FAIL \(x1\.50 < 2\): no read \(the job ends rc 1\); a wrk 4\.1\.0 client is a new kit change, job and row \(HTTP-N0-PREREG-3\)$/);
  assert.equal(low.ok, false);
  assert.match(headroomWord(hr(1500, 0.97), cells).word, /; the hello server is the limit/);
  // review finding 2: a FAILED headroom run (errors, no answers) is not ok, even with a high x.
  const f = headroomWord(hr(9000, 0.5, [{ round: 1, why: 'errors: socket 3, non-2xx 0, deadline 0' }]), cells);
  assert.deepEqual([f.ok, f.x], [false, 9]);
  assert.match(f.word, /^HEADROOM FAIL \(1 FAILED run: a run with errors or no answers\): no read/);
  assert.deepEqual([headroomWord({ ...hr(9000, 0.5), refused: 'HR1: x' }, cells).ok, headroomWord({ ...hr(9000, 0.5), samples: [] }, cells).ok], [false, false]);
  assert.equal(headroomWord(null, cells), null);
});

test('headroom: a run with socket errors, non-2xx or no answers is FAILED; the summary exits 3 (review finding 2)', T, async () => {
  const dir = tmp();
  const hello = (name, ...opts) => {
    const f = path.join(dir, name);
    writeFileSync(f, `#!/bin/sh\nexec "${process.execPath}" "${here('./testdata/fake-server.mjs')}" ${opts.join(' ')} "$@"\n`);
    chmodSync(f, 0o755);
    return f;
  };
  for (const [name, opts, why] of [
    ['errs', ['--rps=300000', '--socket=1000000', '--non2xx=5'], /^errors: socket 1000000, non-2xx 5, deadline 0/],
    ['deadline', ['--rps=300000', '--deadline=2'], /^errors: socket 0, non-2xx 0, deadline 2/],
    ['zero', ['--rps=0'], /^no answers/],
  ]) {
    const out = await cmdHeadroom(base('headroom', { hello: hello(name, ...opts), cpus: 'none', rounds: 2 }));
    assert.equal(out.samples.length, 0, name);
    assert.equal(out.failed.length, 2, name);
    assert.match(out.failed[0].why, why, name);
  }
  // summary: a headroom that is not ok -> exit 3 (the files are written); ok -> exit 0.
  const n0f = path.join(dir, 'n0.json');
  writeFileSync(n0f, JSON.stringify(madeUp({ ratios: [1, 1, 1, 1, 1, 1] })));
  const hrf = (name, rps, failed = []) => {
    const f = path.join(dir, `${name}.json`);
    writeFileSync(f, JSON.stringify({ schema: SCHEMA, kind: 'headroom', cpus: '2', refused: null, failed, samples: [0, 1, 2].map((round) => ({ round, rps, cpu_use: 0.5 })) }));
    return f;
  };
  const sum = (hrFile) => {
    const j = path.join(dir, `s-${path.basename(hrFile)}`);
    const r = spawnSync(process.execPath, [here('./n0.mjs'), 'summary', '--n0', n0f, '--headroom', hrFile, '--a', 'node', '--b', 'node-aa', '--txt', `${j}.txt`, '--json', j], { encoding: 'utf8', timeout: 25_000 });
    return { code: r.status, json: JSON.parse(readFileSync(j, 'utf8')), err: r.stderr };
  };
  const okRun = sum(hrf('ok', 2500));
  assert.deepEqual([okRun.code, okRun.json.headroom.ok], [0, true]);
  const lowRun = sum(hrf('low', 1500));
  assert.deepEqual([lowRun.code, lowRun.json.headroom.ok], [3, false]);
  assert.match(lowRun.err, /the headroom is not ok/);
  const failRun = sum(hrf('failed', 9000, [{ round: 2, why: 'no answers' }]));
  assert.deepEqual([failRun.code, failRun.json.headroom.ok], [3, false]);
});

test('cp0: the arithmetic and the host rule', T, () => {
  const n0 = summarize({ meta: ['host vm1'], n0: madeUp({ ratios: [1, 1, 1, 1, 1, 1] }), headroom: { schema: SCHEMA, kind: 'headroom', cpus: '2', refused: null, samples: [{ rps: 4000, cpu_use: 0.5 }] }, A: 'node', B: 'node-aa' }).json;
  const b0 = { schema: 'ep9-httpb0/v1', kind: 'summary', meta: ['host vm1'], us: { HR1: { 'ep9rt-shim': { median: 600 } }, HR2: { 'ep9rt-shim': { median: 900 } } } };
  const r = cp0({ b0, n0 });
  assert.deepEqual(r.rows.map((x) => [x.route, x.n_us, x.k_floor_us, x.j_plus_k_floor_us, x.below_n]), [
    ['HR1', 1000, 250, 850, 'yes'],
    ['HR2', 1000, 250, 1150, 'no'],
  ]);
  assert.match(r.text, /HR1: n 1000\.000 us .* j \+ k_floor < n: yes \(D, information\)/);
  assert.throws(() => cp0({ b0: { ...b0, meta: ['host vm2'] }, n0 }), /the inputs are of 2 hosts/);
  assert.throws(() => cp0({ b0: { ...b0, meta: [] }, n0 }), /needs a "host" meta line/);
  assert.equal(hostOf(['head x', 'host ep9-x64']), 'ep9-x64');
  // 2 rows: cp0 reads the row it is given (1core: A 1000 req/s; 4core: A 2000 req/s).
  const n2 = summarize({ meta: ['host vm1'], n0: madeUp({ ratios: [1, 1, 1, 1, 1, 1], rows4: true }), headroom: { schema: SCHEMA, kind: 'headroom', cpus: '2', refused: null, samples: [{ rps: 4000, cpu_use: 0.5 }] }, A: 'node', B: 'node-aa' }).json;
  assert.deepEqual(cp0({ b0, n0: n2 }).rows.map((x) => x.n_us), [1000, 1000]);
  assert.deepEqual(cp0({ b0, n0: n2, row: '4core' }).rows.map((x) => [x.n_us, x.below_n]), [[500, 'no'], [500, 'no']]);
  // review finding 2: no CP-0 from a headroom that is not ok or missing; a failed A cell is no data.
  assert.equal(n0.headroom.ok, true);
  const hrOf = (h) => summarize({ meta: ['host vm1'], n0: madeUp({ ratios: [1, 1, 1, 1, 1, 1] }), headroom: h, A: 'node', B: 'node-aa' }).json;
  const low = hrOf({ schema: SCHEMA, kind: 'headroom', cpus: '2', refused: null, samples: [{ rps: 1500, cpu_use: 0.5 }] });
  assert.throws(() => cp0({ b0, n0: low }), /cp0: the N0 headroom is not ok \(HEADROOM FAIL \(x1\.50 < 2\)/);
  const failedHr = hrOf({ schema: SCHEMA, kind: 'headroom', cpus: '2', refused: null, failed: [{ round: 0, why: 'no answers' }], samples: [{ rps: 4000, cpu_use: 0.5 }] });
  assert.throws(() => cp0({ b0, n0: failedHr }), /cp0: the N0 headroom is not ok \(HEADROOM FAIL \(1 FAILED run/);
  assert.throws(() => cp0({ b0, n0: hrOf(null) }), /cp0: the N0 headroom is not ok \(none\)/);
  assert.throws(() => cp0({ b0, n0: { ...n0, headroom: { ...n0.headroom, ok: undefined } } }), /cp0: the N0 headroom is not ok/);
  const sock = summarize({ meta: ['host vm1'], n0: madeUp({ ratios: [1, 1, 1, 1, 1, 1], aExtra: { socket: 3 } }), headroom: { schema: SCHEMA, kind: 'headroom', cpus: '2', refused: null, samples: [{ rps: 4000, cpu_use: 0.5 }] }, A: 'node', B: 'node-aa' }).json;
  const rs = cp0({ b0, n0: sock });
  assert.deepEqual(rs.rows.map((x) => [x.route, x.n_us, x.below_n]), [['HR1', null, 'no data'], ['HR2', null, 'no data']]);
  assert.match(rs.text, /HR1: the N0 cell word is "fail \(socket errors\)": no n; j \+ k_floor < n: no data/);
});

test('check: the real node server answers HR1-HR5; another body is REFUSED', T, async () => {
  const r = await cmdCheck(base('check', { server: [`node=${process.execPath},${here('./serve-node.mjs')}`], routes: 'HR1,HR2,HR3,HR4,HR5', env: ['NODE_ENV=production'] }));
  assert.equal(r.bad, 0, r.text);
  assert.match(r.text, /n0 check node HR4: status 200; content-type application\/json; headers content-type; body "\{\\"hello\\":\\"world\\"\}"/);
  assert.match(r.text, /n0 check node HR1: status 200; content-type text\/plain; charset=UTF-8; headers content-type; body "Hi"/);
  assert.match(r.text, /n0 check node HR3: status 200; content-type text\/plain; charset=UTF-8; headers content-type,x-powered-by; body "1 bun"/);
  assert.match(r.text, /n0 check node HR5: [^\n]*; headers access-control-allow-origin,content-type,cross-origin-opener-policy,cross-origin-resource-policy,origin-agent-cluster,referrer-policy,strict-transport-security,x-content-type-options,x-dns-prefetch-control,x-download-options,x-frame-options,x-mw,x-permitted-cross-domain-policies,x-xss-protection; body "\{\\"id\\":\\"1\\"\}"/);
  const s = await cmdCheck(base('check', { server: [fakeServer('a'), fakeServer('b', '--body=x')], routes: 'HR2' }));
  assert.equal(s.bad, 1);
  assert.match(s.text, /n0 check b: REFUSED HR2/);
});

test('headroom: the fake server as hello', T, async () => {
  // The hello path is one command: the fake server runs through its shebang line.
  const out = await cmdHeadroom(base('headroom', { hello: here('./testdata/fake-server.mjs'), cpus: 'none', rounds: 2 }));
  assert.equal(out.kind, 'headroom');
  assert.deepEqual(out.failed, []);
  assert.deepEqual(out.samples.map((s) => s.rps), [1000, 1000]);
  assert.match(out.expected.HR1, /body "fake \/"/);
});

test('n0.mjs: usage exits', T, () => {
  const run = (...args) => spawnSync(process.execPath, [here('./n0.mjs'), ...args], { encoding: 'utf8', timeout: 25_000 });
  for (const args of [[], ['x'], ['rounds'], ['rounds', '--rounds', '5', '--server', 'a=x', '--server', 'b=x', '--routes', 'HR1', '--row', 'r=none', '--client-cpus', 'none', '--oha', FAKE_OHA, '--work', 'w', '--out', 'o'], ['summary', '--n0', 'x'], ['cp0', '--b0', 'x'], ['rounds', '--warm', 'x']]) {
    assert.equal(run(...args).status, 2, args.join(' '));
  }
});
