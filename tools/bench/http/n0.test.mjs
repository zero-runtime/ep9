// ep9 code (R40 W4-1): the tests of N0 (n0.mjs) with a fake oha (testdata/fake-oha.mjs, on the form
// of testdata/oha-1.17.0.json, a real oha 1.17.0 output) and fake servers
// (testdata/fake-server.mjs): the order and its turn, the oha JSON fields (the deadline class),
// the route check value (the header names), rounds end to end (REFUSED by the body and by the
// header names, FAILED by start, by the oha time limit), the R40 3.7 words (pass, marginal, below,
// fail (FAILED runs), fail (non-2xx), fail (socket errors) on each side, refused, insufficient
// data, void), the 2 hello runs (kfloor: 1 cpu, no --workers; capacity: one worker per cpu; a run
// with errors or no answers is FAILED; the cpu lists), the CPU use of oha inside the -z time, the
// limit word, the client capacity words and gate (not ok = summary exit 3; the 1-core number has
// no gate), the cp0 arithmetic (its row), its host refusal, its refusal of a client capacity or a
// k_floor run that is not ok and no n for a failed cell, check on the real node server, and the
// usage exits. No timing is read.
//   node --test tools/bench/http/n0.test.mjs      (needs bash scripts/sync-http-bench.sh npm)
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { analyzeRounds, capacityWord, cellWord, checkValue, cmdCheck, cmdHello, cmdRounds, cp0, cpuList, cpuUse, freePort, hostOf, kFloorOf, limitOf, parseArgs, parseEnv, parseOha, parseRoutes, parseRow, parseServer, rawRequest, rotate, roundSchedule, SCHEMA, summarize, UsageError, VOID_WORD } from './n0.mjs';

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
  for (const cmd of ['kfloor', 'capacity']) assert.deepEqual([parseArgs([cmd]).rounds, parseArgs([cmd]).warm, parseArgs([cmd]).measure], [3, 5, 15]);
  assert.deepEqual([parseArgs(['rounds']).rounds, parseArgs(['rounds']).warm], [10, 10]);
  assert.equal(parseArgs(['cp0', '--row', '4core']).row1, '4core');
  assert.throws(() => parseArgs(['rounds', '--bogus', '1']), UsageError);
});

test('cpuList and the cpu rules of kfloor and capacity', T, async () => {
  assert.deepEqual([cpuList('2'), cpuList('2-5,8'), cpuList('9,2-4,3'), cpuList('none')], [[2], [2, 3, 4, 5, 8], [2, 3, 4, 9], null]);
  for (const bad of ['', 'a', '5-2', '2-']) assert.throws(() => cpuList(bad), UsageError, bad);
  const no = (cmd, cpus, clientCpus, why) => assert.rejects(cmdHello(base(cmd, { hello: 'no-such-file', cpus, clientCpus })), (e) => e instanceof UsageError && why.test(e.message), `${cmd} ${cpus} ${clientCpus}`);
  await no('capacity', '2-8', '8-15', /^capacity: cpu 8 is in --cpus and in --client-cpus$/);
  await no('kfloor', '9', '8-15', /^kfloor: cpu 9 is in --cpus and in --client-cpus$/);
  await no('capacity', '2', '8-15', /^capacity: --cpus wants at least 2 cpus or none, got 2$/);
  await no('kfloor', '2-3', '8-15', /^kfloor: --cpus wants 1 cpu or none, got 2-3$/);
  await no('capacity', 'x', '8-15', /^bad cpu list x$/);
});

test('cpuUse: only the samples inside the -z time', T, () => {
  // oha at 7.6 cores for a -z of 15 s, then 1 core for 5 s of work on its records (100 ticks a s).
  const samples = [];
  for (let ms = 250; ms <= 20_000; ms += 250) samples.push({ ms, ticks: ms <= 15_000 ? 0.76 * ms : 0.76 * 15_000 + 0.1 * (ms - 15_000) });
  assert.ok(Math.abs(cpuUse(samples, 100, 15) - 7.6) < 1e-9);
  assert.ok(cpuUse(samples, 100, 20) < 6, 'with the later samples the use is too low');
  assert.equal(cpuUse([], 100, 15), null);
  assert.equal(cpuUse([{ ms: 250, ticks: 1 }], 100, 15), null);
  assert.equal(cpuUse([{ ms: 900, ticks: 1 }, { ms: 1001, ticks: 50 }], 100, 1), null, 'one sample inside');
  assert.equal(cpuUse([{ ms: 500, ticks: 10 }, { ms: 1000, ticks: 60 }], 100, 1), 1, 'the edge of the -z time is inside');
});

test('limitOf: which side set the number', T, () => {
  for (const [client, server, want] of [
    [0.97, 0.5, 'client-limited'],
    [0.5, 0.97, 'server-limited'],
    [0.95, 0.95, 'client-limited'],
    [0.5, 0.5, 'client-limited'],
    [0.8999, 0.9, 'server-limited'],
    [0.9, 0.9, 'client-limited'],
    [0.5, 0.8999, 'client-limited'],
    [null, 0.97, 'limit unknown'],
    [0.5, null, 'limit unknown'],
  ]) assert.equal(limitOf(client, server), want, `client ${client} server ${server}`);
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

/** A made-up hello file: 3 runs of `rps`. server and client: the CPU use of each side. */
const capFile = (rps, { server = 3, client = 7.6, failed = [], refused = null, n = 3, cpus = '2-7', clientCpus = '8-15' } = {}) => ({ schema: SCHEMA, kind: 'capacity', workers: 6, cpus, client_cpus: clientCpus, refused, failed, samples: Array.from({ length: n }, (_, round) => ({ round, rps, cpu_use: server, client_cpu_use: client })) });
const kfFile = (rps, { failed = [], refused = null, n = 3 } = {}) => ({ schema: SCHEMA, kind: 'kfloor', workers: null, cpus: '2', client_cpus: '8-15', refused, failed, samples: Array.from({ length: n }, (_, round) => ({ round, rps, cpu_use: 1.004, client_cpu_use: 1.5 })) });
const flat = [1, 1, 1, 1, 1, 1];

test('summary: the smoke case: a full 1-core hello server does not fail the client', T, () => {
  // ep9-x64, 2026-12-17: hello on 1 core 114054 req/s at 1.004 of 1 core, best node median 77772.
  // The old check (hello on 1 core over node) said "HEADROOM FAIL (x1.47 < 2)".
  const n0 = madeUp({ ratios: flat });
  for (const x of n0.samples) x.rps = 77772;
  const s = summarize({ n0, kfloor: kfFile(114054), capacity: capFile(400000), A: 'node', B: 'node-aa' });
  assert.deepEqual([s.json.client_capacity.ok, s.json.client_capacity.word], [true, 'client ok (x5.14, client-limited)']);
  assert.deepEqual([s.json.k_floor.ok, s.json.k_floor.us.toFixed(3), s.json.k_floor.cpu_use], [true, '8.768', 1.004]);
  assert.match(s.text, /\nk_floor input: hello on 1 core \(cpu 2\) 114054 req\/s n=3 \(CPU use 1\.004 of 1 core\): k_floor 8\.768 us \(cp0 only; not a client check\)\n$/);
  assert.match(s.text, /\nclient capacity: oha on cpus 8-15 reached 400000 req\/s n=3 against hello with 6 workers on cpus 2-7; CPU use client 7\.60 of 8 \(0\.95\), server 3\.00 of 6 \(0\.50\): client-limited; best server median 77772 req\/s: client ok \(x5\.14, client-limited\)\n  this client supports up to 200000 req\/s in one cell \(capacity \/ 2\); one-thread ceiling \(hello on 1 core\) 114054 req\/s: covered\n/);
});

test('summary: the client capacity words and the gate (ok)', T, () => {
  const cells = analyzeRounds(madeUp({ ratios: flat }), 'node', 'node-aa');
  const w = (...a) => {
    const c = capacityWord(capFile(...a), cells);
    return [c.ok, c.word];
  };
  assert.deepEqual(w(2500), [true, 'client ok (x2.50, client-limited)']);
  assert.deepEqual(w(2000), [true, 'client ok (x2.00, client-limited)'], 'the factor 2 is ok');
  assert.deepEqual(w(2500, { server: 5.9, client: 4 }), [true, 'client ok (x2.50, server-limited)']);
  assert.deepEqual(w(1500), [false, 'CLIENT CAPACITY FAIL (x1.50 < 2, client-limited): no read (the job ends rc 1); next step: a wrk 4.1.0 client, a new kit change, job and row (R40 3.7)']);
  const shown = 'no read (the job ends rc 1); the client is not shown to be the limit: more server cpus, a new job and row';
  assert.deepEqual(w(1500, { server: 5.9, client: 4 }), [false, `CLIENT CAPACITY NOT SHOWN (x1.50 < 2, server-limited): ${shown}`]);
  assert.deepEqual(w(1500, { server: null, client: null }), [false, `CLIENT CAPACITY NOT SHOWN (x1.50 < 2, limit unknown): ${shown}`]);
  assert.equal(capacityWord(capFile(1500, { cpus: 'none', clientCpus: 'none' }), cells).limit, 'limit unknown', 'no cpu count with no pin');
  // A FAILED run (errors, no answers) is not ok, even with a high x; also REFUSED and no samples.
  const bad = [{ round: 1, why: 'errors: socket 3, non-2xx 0, deadline 0' }];
  assert.deepEqual(w(9000, { failed: bad, n: 2 }), [false, 'CLIENT CAPACITY FAIL (1 FAILED run: errors or no answers): no read (the job ends rc 1)']);
  assert.deepEqual(w(9000, { refused: 'HR1: x' }), [false, 'CLIENT CAPACITY REFUSED (HR1: x): no read']);
  assert.deepEqual(w(9000, { n: 0 }), [false, 'CLIENT CAPACITY NO DATA: no read']);
  assert.equal(capacityWord(null, cells), null);
  // The reasons are in the text; a file of another kind is an error.
  const t = summarize({ n0: madeUp({ ratios: flat }), kfloor: kfFile(4000, { refused: 'HR1: y' }), capacity: capFile(9000, { failed: bad, n: 2 }), A: 'node', B: 'node-aa' });
  assert.match(t.text, /\n  capacity run 2: FAILED: errors: socket 3, non-2xx 0, deadline 0\n  kfloor: REFUSED: HR1: y\n$/);
  assert.throws(() => summarize({ n0: madeUp({ ratios: flat }), capacity: kfFile(1), A: 'node', B: 'node-aa' }), /--capacity: not a ep9-httpn0\/v2 capacity file/);
  assert.throws(() => summarize({ n0: madeUp({ ratios: flat }), kfloor: capFile(1), A: 'node', B: 'node-aa' }), /--kfloor: not a ep9-httpn0\/v2 kfloor file/);
  const none = summarize({ n0: madeUp({ ratios: flat }), A: 'node', B: 'node-aa' });
  assert.deepEqual([none.json.client_capacity, none.json.k_floor], [null, null]);
  assert.doesNotMatch(none.text, /client capacity|k_floor/);
});

test('summary: the best median is over both servers; capacity / 2 and the one-thread ceiling', T, () => {
  // B (ep9 in MVP-4) is above A: B is the number that the client must double.
  const sum = (cap, kf) => summarize({ n0: madeUp({ ratios: flat.map(() => 1.5) }), kfloor: kf, capacity: cap, A: 'node', B: 'node-aa' });
  const c = sum(capFile(2400), kfFile(1100)).json.client_capacity;
  assert.deepEqual([c.best_rps, c.ok, c.x, c.max_read_rps, c.one_thread_covered], [1500, false, 1.6, 1200, true]);
  const n = sum(capFile(3100), kfFile(1600));
  assert.deepEqual([n.json.client_capacity.ok, n.json.client_capacity.max_read_rps, n.json.client_capacity.one_thread_covered], [true, 1550, false]);
  assert.match(n.text, /this client supports up to 1550 req\/s in one cell \(capacity \/ 2\); one-thread ceiling \(hello on 1 core\) 1600 req\/s: not covered\n/);
  // No number of a run with a FAILED part, and no ceiling without a good kfloor run.
  assert.deepEqual([sum(capFile(9000, { failed: [{ round: 0, why: 'x' }] }), kfFile(1)).json.client_capacity.max_read_rps, sum(capFile(9000), null).json.client_capacity.one_thread_covered], [null, null]);
  assert.match(sum(capFile(9000), kfFile(1100, { failed: [{ round: 0, why: 'x' }] })).text, /req\/s: not known\n/);
  assert.equal(kFloorOf(kfFile(4000)).ok, true);
  for (const x of [{ failed: [{ round: 0, why: 'x' }] }, { refused: 'x' }, { n: 0 }]) assert.equal(kFloorOf(kfFile(4000, x)).ok, false);
});

/** An executable that writes its arguments (one line per start) to <name>.args and then runs the
 * fake server with `opts` and the port (its last argument). */
const helloScript = (dir, name, ...opts) => {
  const f = path.join(dir, name);
  writeFileSync(f, `#!/bin/sh\necho "$*" >> "${f}.args"\nfor port; do :; done\nexec "${process.execPath}" "${here('./testdata/fake-server.mjs')}" ${opts.join(' ')} "$port"\n`);
  chmodSync(f, 0o755);
  return f;
};

test('kfloor and capacity: the server command; a run with errors or no answers is FAILED', T, async () => {
  const dir = tmp();
  for (const [kind, args, workers] of [['kfloor', /^\d+$/, null], ['capacity', /^--workers=4 \d+$/, 4]]) {
    const hello = helloScript(dir, `ok-${kind}`);
    const ok = await cmdHello(base(kind, { hello, cpus: 'none', rounds: 2 }));
    assert.deepEqual([ok.schema, ok.kind, ok.workers, ok.refused, ok.failed], [SCHEMA, kind, workers, null, []]);
    assert.deepEqual(ok.samples.map((s) => s.rps), [1000, 1000]);
    assert.match(ok.expected.HR1, /body "fake \/"/);
    for (const s of ok.samples) assert.ok('client_cpu_use' in s && 'cpu_use' in s);
    const starts = readFileSync(`${hello}.args`, 'utf8').trim().split('\n');
    assert.equal(starts.length, 2);
    for (const a of starts) assert.match(a, args, kind);
    for (const [name, opts, why] of [
      ['errs', ['--rps=300000', '--socket=1000000', '--non2xx=5'], /^errors: socket 1000000, non-2xx 5, deadline 0/],
      ['deadline', ['--rps=300000', '--deadline=2'], /^errors: socket 0, non-2xx 0, deadline 2/],
      ['zero', ['--rps=0'], /^no answers/],
    ]) {
      const out = await cmdHello(base(kind, { hello: helloScript(dir, `${name}-${kind}`, ...opts), cpus: 'none', rounds: 1 }));
      assert.deepEqual([out.samples.length, out.failed.length], [0, 1], `${kind} ${name}`);
      assert.match(out.failed[0].why, why, `${kind} ${name}`);
    }
  }
});

test('summary: exit 3 when the client capacity is not ok; the 1-core number has no gate', T, () => {
  const dir = tmp();
  const write = (name, v) => {
    const f = path.join(dir, `${name}.json`);
    writeFileSync(f, JSON.stringify(v));
    return f;
  };
  const n0f = write('n0', madeUp({ ratios: flat }));
  const sum = (name, ...flags) => {
    const j = path.join(dir, `s-${name}.json`);
    const r = spawnSync(process.execPath, [here('./n0.mjs'), 'summary', '--n0', n0f, ...flags, '--a', 'node', '--b', 'node-aa', '--txt', `${j}.txt`, '--json', j], { encoding: 'utf8', timeout: 25_000 });
    return { code: r.status, cap: JSON.parse(readFileSync(j, 'utf8')).client_capacity, err: r.stderr };
  };
  const lowKf = write('kf-low', kfFile(1500));
  const okRun = sum('ok', '--kfloor', lowKf, '--capacity', write('cap-ok', capFile(2500)));
  assert.deepEqual([okRun.code, okRun.cap.ok], [0, true], 'x1.50 of the 1-core run is not a client check');
  const low = sum('low', '--kfloor', lowKf, '--capacity', write('cap-low', capFile(1500)));
  assert.deepEqual([low.code, low.cap.ok], [3, false]);
  assert.match(low.err, /the client capacity is not ok, exit 3: CLIENT CAPACITY FAIL \(x1\.50 < 2, client-limited\)/);
  const failRun = sum('failed', '--kfloor', lowKf, '--capacity', write('cap-failed', capFile(9000, { failed: [{ round: 2, why: 'no answers' }] })));
  assert.deepEqual([failRun.code, failRun.cap.ok], [3, false]);
  assert.deepEqual([sum('kf-only', '--kfloor', lowKf).code, sum('none').code], [0, 0]);
});

test('cp0: the arithmetic and the host rule', T, () => {
  const sumOf = ({ n0 = madeUp({ ratios: flat }), kfloor = kfFile(4000), capacity = capFile(9000) } = {}) => summarize({ meta: ['host vm1'], n0, kfloor, capacity, A: 'node', B: 'node-aa' }).json;
  const n0 = sumOf();
  const b0 = { schema: 'ep9-httpb0/v1', kind: 'summary', meta: ['host vm1'], us: { HR1: { 'ep9rt-shim': { median: 600 } }, HR2: { 'ep9rt-shim': { median: 900 } } } };
  const r = cp0({ b0, n0 });
  // k_floor is of the 1-core run (4000 req/s), not of the capacity run (9000).
  assert.deepEqual(r.rows.map((x) => [x.route, x.n_us, x.k_floor_us, x.j_plus_k_floor_us, x.below_n]), [
    ['HR1', 1000, 250, 850, 'yes'],
    ['HR2', 1000, 250, 1150, 'no'],
  ]);
  assert.match(r.text, /HR1: n 1000\.000 us .* j \+ k_floor < n: yes \(D, information\)/);
  assert.throws(() => cp0({ b0: { ...b0, meta: ['host vm2'] }, n0 }), /the inputs are of 2 hosts/);
  assert.throws(() => cp0({ b0: { ...b0, meta: [] }, n0 }), /needs a "host" meta line/);
  assert.throws(() => cp0({ b0, n0: { ...n0, schema: 'ep9-httpn0/v1' } }), /not a ep9-httpn0\/v2 summary file/);
  assert.equal(hostOf(['head x', 'host ep9-x64']), 'ep9-x64');
  // 2 rows: cp0 reads the row it is given (1core: A 1000 req/s; 4core: A 2000 req/s).
  const n2 = sumOf({ n0: madeUp({ ratios: flat, rows4: true }) });
  assert.deepEqual(cp0({ b0, n0: n2 }).rows.map((x) => x.n_us), [1000, 1000]);
  assert.deepEqual(cp0({ b0, n0: n2, row: '4core' }).rows.map((x) => [x.n_us, x.below_n]), [[500, 'no'], [500, 'no']]);
  // No CP-0 from a client capacity that is not ok or missing.
  assert.equal(n0.client_capacity.ok, true);
  assert.throws(() => cp0({ b0, n0: sumOf({ capacity: capFile(1500) }) }), /cp0: the N0 client capacity is not ok \(CLIENT CAPACITY FAIL \(x1\.50 < 2/);
  assert.throws(() => cp0({ b0, n0: sumOf({ capacity: capFile(1500, { server: 5.9, client: 4 }) }) }), /cp0: the N0 client capacity is not ok \(CLIENT CAPACITY NOT SHOWN/);
  assert.throws(() => cp0({ b0, n0: sumOf({ capacity: capFile(9000, { failed: [{ round: 0, why: 'no answers' }] }) }) }), /cp0: the N0 client capacity is not ok \(CLIENT CAPACITY FAIL \(1 FAILED run/);
  assert.throws(() => cp0({ b0, n0: sumOf({ capacity: null }) }), /cp0: the N0 client capacity is not ok \(none\)/);
  assert.throws(() => cp0({ b0, n0: { ...n0, client_capacity: { ...n0.client_capacity, ok: undefined } } }), /cp0: the N0 client capacity is not ok/);
  // Nor from a k_floor run that is FAILED, REFUSED, empty or missing; a low one is a good input.
  for (const kfloor of [kfFile(4000, { failed: [{ round: 0, why: 'x' }] }), kfFile(4000, { refused: 'x' }), kfFile(4000, { n: 0 })]) assert.throws(() => cp0({ b0, n0: sumOf({ kfloor }) }), /cp0: the N0 k_floor run is not ok \(a FAILED, REFUSED or empty run/);
  assert.throws(() => cp0({ b0, n0: sumOf({ kfloor: null }) }), /cp0: the N0 k_floor run is not ok \(none\)/);
  assert.equal(cp0({ b0, n0: sumOf({ kfloor: kfFile(1250) }) }).rows[0].k_floor_us, 800);
  // A failed A cell is no data.
  const rs = cp0({ b0, n0: sumOf({ n0: madeUp({ ratios: flat, aExtra: { socket: 3 } }) }) });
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

test('n0.mjs: usage exits', T, () => {
  const run = (...args) => spawnSync(process.execPath, [here('./n0.mjs'), ...args], { encoding: 'utf8', timeout: 25_000 });
  const helloFlags = ['--hello', 'h', '--oha', FAKE_OHA, '--work', path.join(tmp(), 'w'), '--out', 'o'];
  for (const args of [[], ['x'], ['rounds'], ['headroom', ...helloFlags, '--cpus', '2', '--client-cpus', '8-15'], ['kfloor'], ['capacity', ...helloFlags, '--cpus', '2-8', '--client-cpus', '8-15'], ['capacity', ...helloFlags, '--cpus', '2', '--client-cpus', '8-15'], ['kfloor', ...helloFlags, '--cpus', '2-3', '--client-cpus', '8-15'], ['rounds', '--rounds', '5', '--server', 'a=x', '--server', 'b=x', '--routes', 'HR1', '--row', 'r=none', '--client-cpus', 'none', '--oha', FAKE_OHA, '--work', 'w', '--out', 'o'], ['summary', '--n0', 'x'], ['cp0', '--b0', 'x'], ['rounds', '--warm', 'x']]) {
    assert.equal(run(...args).status, 2, args.join(' '));
  }
});
