#!/usr/bin/env node
// ep9 code (R40 W4-1): N0, the server rounds of the HTTP bench kit (R40 3.7, MD-11), the client
// capacity check, the summary with the R40 3.7 rule and the CP-0 arithmetic. The VM job runs it on
// ep9-x64 and ep9-arm64 (never CI, never the Mac for a number); the statistics are
// tools/bench/lib/stats.mjs (PERF-NOISE).
//
//   node n0.mjs rounds   --server NAME=CMD[,ARG...] --server NAME=CMD[,ARG...] --routes HR1,...
//                        --row NAME=CPUS [--row ...] --client-cpus CPUS --oha PATH [--conns 100]
//                        [--warm 10] [--measure 15] [--rounds 10] [--port-base 3100]
//                        [--start-timeout 15] [--oha-slack 30] [--env K=V ...] --work DIR --out FILE
//   node n0.mjs kfloor   --hello PATH --cpus CPU --client-cpus CPUS --oha PATH [--conns 100]
//                        [--warm 5] [--measure 15] [--rounds 3] [--port-base 3100]
//                        [--start-timeout 15] [--oha-slack 30] --work DIR --out FILE
//   node n0.mjs capacity (the flags of kfloor; --cpus wants at least 2 cpus)
//   node n0.mjs check    --server NAME=CMD[,ARG...] [...] --routes HR1,... [--env K=V ...]
//                        [--port-base 3100] [--start-timeout 15] [--work DIR]
//   node n0.mjs summary  [--meta FILE] --n0 FILE [--kfloor FILE] [--capacity FILE] --a NAME
//                        --b NAME --txt FILE --json FILE
//   node n0.mjs cp0      --b0 FILE --n0 FILE [--b0-cell ep9rt-shim] [--row 1core]
//
// A server command gets the port as its last argument and must answer GET /health with 200.
// rounds. For each row (a server cpu set) and round, the routes in an order that turns by one each
// round, and per route the 2 servers, A then B in even rounds and B then A in odd rounds (paired
// rounds). One run: a new port; start the server (under `taskset -c CPUS`; taskset execs, so the
// saved PID is the server's); wait for /health (every 50 ms, at most --start-timeout s); the route
// check (one request per route of --routes on a new connection; status, Content-Type, the sorted
// set of header names but date, connection, keep-alive, content-length and transfer-encoding, and
// the body bytes; the first good check of a route is the expected value, another value makes the
// server REFUSED: no more runs); oha warm-up (--warm s, dropped); the server's CPU ticks
// (/proc/<pid>/stat), oha measure (--measure s), the CPU ticks again, VmHWM and VmRSS; stop:
// SIGTERM to the saved PID, at most 5 s, then SIGKILL to the same PID. oha runs as
// `[taskset -c CLIENT] oha --no-tui --output-format json -c N -z <s>s -w -o FILE [-m POST -d BODY
// -T TYPE] URL` (-w: at the deadline oha waits for the running requests, so no request is cut);
// each oha run has a time limit of its -z time + --oha-slack s (then the runner kills that PID).
// A start, check or oha run that fails is a FAILED run (no number; the rounds go on). CPUS "none"
// or no taskset on the host: no pin (a NOTE line). No /proc: CPU and memory are null.
// kfloor and capacity. The hello server (tools/bench/http/hello) alone on --cpus, route HR1, the
// oha command of the rounds, --rounds runs. Each run gives the req/s, the server's CPU use (CPU s /
// measured s) and the client's CPU use (oha's own ticks every 250 ms, only those inside the -z
// time: after it oha works on its records, and that is not load). A run with a socket error, a
// non-2xx answer, a deadline error or no answer is a FAILED run (oha counts failed requests in
// requestsPerSec).
//   kfloor    1 runtime on 1 cpu. This core is full before oha is, so the run is the limit of the
//             server: it gives k_floor of cp0 and says nothing about the client.
//   capacity  --workers=<the count of --cpus> (4 with cpus "none"): more server CPU than the client
//             can use, so the run is the limit of the client (the client check).
// summary. Per row and route: the req/s of A and B per round (oha summary.requestsPerSec), the
// per-round ratio B / A and stats.mjs verdict against 1.00 (n = 10: ranks 2 and 9). The word (R40
// 3.7): pass = the whole interval above 1.00 and 0 non-2xx answers and 0 socket errors on both
// sides in all measured rounds and no FAILED run; else, in this order: refused (a route check),
// fail (FAILED runs) (a run of the cell with no number: a start, the route check, oha or the
// server failed), fail (non-2xx), fail (socket errors), insufficient data (n < 6), void (the IQR
// is above 5% of the median: the host was not quiet; run again, P10), marginal (the interval
// holds 1.00), below. Beside: p50 and p99 of the median round, VmHWM, CPU s per 1,000 requests, bytes per
// response. The client check: x = the capacity median over the best server median (both servers, all
// cells). The limit word: a side is full at 0.90 of its cpus or more; the server full and the
// client not = server-limited (the client can do more); else client-limited; no CPU numbers = limit
// unknown. ok (summary.json client_capacity.ok) only when x is at least 2 and no capacity run was
// FAILED or REFUSED. Below 2 there is no read: client-limited = CLIENT CAPACITY FAIL (wrk 4.1.0 is
// the next step); else CLIENT CAPACITY NOT SHOWN (the client was not the limit: more server cpus).
// With a --capacity file that is not ok the summary exits 3 (the files are written). It also prints
// capacity / 2: the highest req/s of one cell that this client supports. The kfloor file has no
// gate here.
// cp0 (R40 3.5; D arithmetic, no decision word): per case n = 1e6 / the A median req/s of the row,
// k_floor = 1e6 / the kfloor hello median req/s, j = the B0 cell median; j + k_floor against n. It
// refuses an N0 summary whose client_capacity or k_floor is not ok or missing; a cell with a fail
// or refused word gives no n ("no data").
// Every number is "provisional (no gate host)".
import { spawn, spawnSync } from 'node:child_process';
import { closeSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, writeFileSync } from 'node:fs';
import net from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { CASES } from './cases.mjs';
import { median, medianRanks, sorted, verdict } from '../lib/stats.mjs';

export const SCHEMA = 'ep9-httpn0/v2';
export const LABEL = 'provisional (no gate host)';
export const HEADROOM_MIN = 2;
/** A side (client or server) is full when it used at least this share of its cpus. */
export const FULL_USE = 0.9;

export class UsageError extends Error {}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (s) => process.stderr.write(`n0: ${s}\n`);

// ---- order ----

export function rotate(xs, k) {
  const n = xs.length;
  const s = ((k % n) + n) % n;
  return [...xs.slice(s), ...xs.slice(0, s)];
}

/** The rounds order: rows x rounds x routes (turned by one per round) x servers (A B in even
 * rounds, B A in odd rounds). */
export function roundSchedule(rows, routes, servers, rounds) {
  const out = [];
  for (const row of rows) {
    for (let r = 0; r < rounds; r++) {
      for (const route of rotate(routes, r)) {
        for (const server of r % 2 === 0 ? servers : [...servers].reverse()) out.push({ row, round: r, route, server });
      }
    }
  }
  return out;
}

// ---- command line pieces ----

export function parseServer(spec) {
  const eq = spec.indexOf('=');
  if (eq < 1) throw new UsageError(`--server wants NAME=CMD[,ARG...], got ${spec}`);
  const name = spec.slice(0, eq);
  const argv = spec.slice(eq + 1).split(',');
  if (!/^[A-Za-z0-9_.-]+$/.test(name) || !argv[0]) throw new UsageError(`--server wants NAME=CMD[,ARG...], got ${spec}`);
  return { name, argv };
}

const CPUS_RE = /^(none|[0-9]+(-[0-9]+)?(,[0-9]+(-[0-9]+)?)*)$/;

/** The sorted cpu ids of a cpu list ('2-5,8'), or null for 'none'. */
export function cpuList(spec) {
  if (!CPUS_RE.test(spec)) throw new UsageError(`bad cpu list ${spec}`);
  if (spec === 'none') return null;
  const ids = new Set();
  for (const part of spec.split(',')) {
    const [a, b = a] = part.split('-').map(Number);
    if (b < a) throw new UsageError(`bad cpu range ${part}`);
    for (let i = a; i <= b; i++) ids.add(i);
  }
  return [...ids].sort((x, y) => x - y);
}

export function parseRow(spec) {
  const eq = spec.indexOf('=');
  const name = spec.slice(0, eq);
  const cpus = spec.slice(eq + 1);
  if (eq < 1 || !/^[A-Za-z0-9_.-]+$/.test(name) || !CPUS_RE.test(cpus)) throw new UsageError(`--row wants NAME=CPUS (e.g. 1core=2, 4core=2-5, mac=none), got ${spec}`);
  return { name, cpus };
}

export function parseEnv(list) {
  const env = {};
  for (const e of list) {
    const eq = e.indexOf('=');
    if (eq < 1) throw new UsageError(`--env wants K=V, got ${e}`);
    env[e.slice(0, eq)] = e.slice(eq + 1);
  }
  return env;
}

export function parseRoutes(s) {
  const routes = s.split(',');
  for (const r of routes) if (!Object.hasOwn(CASES, r)) throw new UsageError(`--routes: unknown route ${r}`);
  if (new Set(routes).size !== routes.length) throw new UsageError('--routes: a route twice');
  return routes;
}

// ---- host ----

let tasksetMemo;
export function haveTaskset() {
  if (tasksetMemo === undefined) {
    const r = spawnSync('taskset', ['--version'], { stdio: 'ignore', timeout: 10_000 });
    tasksetMemo = !r.error && r.status === 0;
  }
  return tasksetMemo;
}

export function pinned(cpus, argv) {
  return cpus !== 'none' && haveTaskset() ? ['taskset', '-c', cpus, ...argv] : argv;
}

let tckMemo;
function clkTck() {
  if (tckMemo === undefined) {
    const r = spawnSync('getconf', ['CLK_TCK'], { encoding: 'utf8', timeout: 10_000 });
    tckMemo = r.status === 0 && /^\d+$/.test(r.stdout.trim()) ? Number(r.stdout.trim()) : 100;
  }
  return tckMemo;
}

/** utime + stime of a process in ticks (all its threads), or null (no /proc, or gone). */
export function procTicks(pid) {
  try {
    const s = readFileSync(`/proc/${pid}/stat`, 'utf8');
    const f = s.slice(s.lastIndexOf(')') + 2).split(' ');
    return Number(f[11]) + Number(f[12]);
  } catch {
    return null;
  }
}

/** The CPU use (CPU s per s) of an oha run from its tick samples [{ ms, ticks }] (ms since the
 * spawn), from the first to the last sample inside the -z time (`seconds`). The later samples are
 * dropped: after the deadline oha works on its records, which is not client load. Null with fewer
 * than 2 samples inside. */
export function cpuUse(samples, tck, seconds) {
  const s = samples.filter((x) => x.ms <= seconds * 1000);
  if (s.length < 2) return null;
  const a = s[0];
  const b = s[s.length - 1];
  return b.ms > a.ms ? ((b.ticks - a.ticks) / tck) / ((b.ms - a.ms) / 1000) : null;
}

/** VmHWM and VmRSS in kB, or nulls. */
export function procMem(pid) {
  try {
    const s = readFileSync(`/proc/${pid}/status`, 'utf8');
    const kb = (k) => {
      const m = new RegExp(`^${k}:\\s+(\\d+) kB$`, 'm').exec(s);
      return m ? Number(m[1]) : null;
    };
    return { vmhwm_kb: kb('VmHWM'), vmrss_kb: kb('VmRSS') };
  } catch {
    return { vmhwm_kb: null, vmrss_kb: null };
  }
}

/** The next port from `from` that this process can bind on 127.0.0.1. */
export async function freePort(from) {
  for (let p = from; p < 65536; p++) {
    const ok = await new Promise((resolve) => {
      const s = net.createServer();
      s.once('error', () => resolve(false));
      s.listen(p, '127.0.0.1', () => s.close(() => resolve(true)));
    });
    if (ok) return p;
  }
  throw new Error(`no free port from ${from}`);
}

// ---- one HTTP request on a new connection (the route check) ----

function dechunk(buf) {
  const parts = [];
  let i = 0;
  for (;;) {
    const eol = buf.indexOf('\r\n', i);
    if (eol < 0) throw new Error('bad chunked body');
    const size = parseInt(buf.subarray(i, eol).toString('latin1').split(';')[0], 16);
    if (!Number.isFinite(size)) throw new Error('bad chunk size');
    if (size === 0) return Buffer.concat(parts);
    parts.push(buf.subarray(eol + 2, eol + 2 + size));
    i = eol + 2 + size + 2;
  }
}

/** The header names that the route check leaves out: they change per answer or per connection. */
export const CHECK_SKIP_HEADERS = new Set(['date', 'connection', 'keep-alive', 'content-length', 'transfer-encoding']);

/** One request with Connection: close; { status, contentType, headerNames (sorted, without
 * CHECK_SKIP_HEADERS), body (Buffer), headerBytes }. */
export function rawRequest(port, spec, timeoutMs) {
  return new Promise((resolve, reject) => {
    const body = spec.body === null || spec.body === undefined ? null : Buffer.from(spec.body);
    let head = `${spec.method} ${spec.path} HTTP/1.1\r\nHost: 127.0.0.1:${port}\r\nConnection: close\r\n`;
    if (body) head += `Content-Type: ${spec.contentType}\r\nContent-Length: ${body.length}\r\n`;
    const chunks = [];
    const sock = net.connect({ host: '127.0.0.1', port });
    const timer = setTimeout(() => {
      sock.destroy();
      reject(new Error(`no full answer in ${timeoutMs} ms`));
    }, timeoutMs);
    sock.on('connect', () => sock.end(body ? Buffer.concat([Buffer.from(head + '\r\n'), body]) : head + '\r\n'));
    sock.on('data', (d) => chunks.push(d));
    sock.on('error', (e) => {
      clearTimeout(timer);
      reject(e);
    });
    sock.on('close', () => {
      clearTimeout(timer);
      const all = Buffer.concat(chunks);
      const end = all.indexOf('\r\n\r\n');
      if (end < 0) return reject(new Error('no answer head'));
      const lines = all.subarray(0, end).toString('latin1').split('\r\n');
      const m = /^HTTP\/1\.[01] (\d{3})/.exec(lines[0]);
      if (!m) return reject(new Error(`bad status line ${JSON.stringify(lines[0])}`));
      const headers = lines.slice(1).map((l) => [l.slice(0, l.indexOf(':')).toLowerCase(), l.slice(l.indexOf(':') + 1).trim()]);
      const get = (k) => headers.find((h) => h[0] === k)?.[1] ?? null;
      let b = all.subarray(end + 4);
      try {
        if ((get('transfer-encoding') ?? '').toLowerCase() === 'chunked') b = dechunk(b);
        else if (get('content-length') !== null) b = b.subarray(0, Number(get('content-length')));
      } catch (e) {
        return reject(e);
      }
      const headerNames = [...new Set(headers.map((h) => h[0]).filter((n) => !CHECK_SKIP_HEADERS.has(n)))].sort();
      resolve({ status: Number(m[1]), contentType: get('content-type'), headerNames, body: b, headerBytes: end + 4 });
    });
  });
}

/** The check value of one route answer (R40 3.7: status, Content-Type, body bytes; and the set of
 * header names, so that a server that sends fewer headers, with less work, is REFUSED). */
export const checkValue = (a) => `status ${a.status}; content-type ${a.contentType}; headers ${a.headerNames.join(',')}; body ${JSON.stringify(a.body.toString('latin1'))}`;

// ---- servers ----

export async function startServer(srv, { port, cpus, env, logFile, startTimeoutS }) {
  const argv = pinned(cpus, [...srv.argv, String(port)]);
  const fd = openSync(logFile, 'a');
  let child;
  try {
    child = spawn(argv[0], argv.slice(1), { stdio: ['ignore', fd, fd], env: { ...process.env, ...env } });
  } finally {
    closeSync(fd);
  }
  const h = { child, pid: child.pid, exited: null, ok: false, why: '' };
  h.done = new Promise((resolve) => {
    child.once('exit', (code, signal) => {
      h.exited = { code, signal };
      resolve();
    });
    child.once('error', (e) => {
      h.exited ??= { code: null, signal: e.code ?? 'error' };
      resolve();
    });
  });
  const t0 = Date.now();
  while (Date.now() - t0 < startTimeoutS * 1000) {
    if (h.exited) {
      h.why = `the server ended (${h.exited.code ?? h.exited.signal}) before it answered /health`;
      return h;
    }
    const a = await rawRequest(port, { method: 'GET', path: '/health', body: null }, 1000).catch(() => null);
    if (a && a.status === 200) {
      h.ok = true;
      return h;
    }
    await sleep(50);
  }
  h.why = `no 200 on /health in ${startTimeoutS} s`;
  return h;
}

/** SIGTERM to the saved PID, at most 5 s, then SIGKILL to the same PID. */
export async function stopServer(h) {
  if (h.exited || h.pid === undefined) return 'not running';
  h.child.kill('SIGTERM');
  if (await Promise.race([h.done.then(() => true), sleep(5000).then(() => false)])) return 'SIGTERM';
  h.child.kill('SIGKILL');
  await Promise.race([h.done, sleep(5000)]);
  return 'SIGKILL';
}

// ---- oha ----

export function ohaArgs(o, port, spec, seconds, outFile) {
  const args = ['--no-tui', '--output-format', 'json', '-c', String(o.conns), '-z', `${seconds}s`, '-w', '-o', outFile];
  if (spec.method !== 'GET') args.push('-m', spec.method);
  if (spec.body !== null) args.push('-d', spec.body, '-T', spec.contentType);
  args.push(`http://127.0.0.1:${port}${spec.path}`);
  return args;
}

/** One oha run with a time limit; samples oha's own CPU ticks every 250 ms (`ticks`: the last one;
 * `cpu_use`: the use inside the -z time, see cpuUse). */
export function runOha(o, port, spec, seconds, outFile) {
  const argv = pinned(o.clientCpus, [o.oha, ...ohaArgs(o, port, spec, seconds, outFile)]);
  return new Promise((resolve) => {
    let err = '';
    const child = spawn(argv[0], argv.slice(1), { stdio: ['ignore', 'ignore', 'pipe'] });
    child.stderr.on('data', (d) => (err = (err + d).slice(-2000)));
    const t0 = performance.now();
    const samples = [];
    let timedOut = false;
    const poll = setInterval(() => {
      const ticks = procTicks(child.pid);
      if (ticks !== null) samples.push({ ms: performance.now() - t0, ticks });
    }, 250);
    const limit = setTimeout(() => {
      timedOut = true;
      child.kill('SIGKILL');
    }, (seconds + o.ohaSlack) * 1000);
    const done = (status, signal) => {
      clearInterval(poll);
      clearTimeout(limit);
      const ticks = samples.length ? samples[samples.length - 1].ticks : null;
      resolve({ status, signal, timedOut, stderr: err, ticks, cpu_use: cpuUse(samples, clkTck(), seconds) });
    };
    child.once('error', (e) => done(null, e.code ?? 'error'));
    child.once('exit', (status, signal) => done(status, signal));
  });
}

/** The fields of an oha 1.17.0 JSON output that N0 reads. */
export function parseOha(j) {
  const s = j.summary;
  if (!s || typeof s.requestsPerSec !== 'number') throw new Error('oha JSON: no summary.requestsPerSec');
  const codes = j.statusCodeDistribution ?? {};
  const errors = j.errorDistribution ?? {};
  let responses = 0;
  let non2xx = 0;
  for (const [k, v] of Object.entries(codes)) {
    responses += v;
    if (!/^2\d\d$/.test(k)) non2xx += v;
  }
  let deadline = 0;
  let socket = 0;
  for (const [k, v] of Object.entries(errors)) {
    if (/deadline/i.test(k)) deadline += v;
    else socket += v;
  }
  const lp = j.latencyPercentiles ?? {};
  return {
    rps: s.requestsPerSec,
    total_s: s.total,
    responses,
    non2xx,
    socket,
    deadline,
    errors,
    p50_ms: typeof lp.p50 === 'number' ? lp.p50 * 1000 : null,
    p99_ms: typeof lp.p99 === 'number' ? lp.p99 * 1000 : null,
    body_bytes: s.sizePerRequest ?? null,
  };
}

// ---- rounds ----

async function checkRoutes(port, routes) {
  const out = {};
  for (const r of routes) {
    const a = await rawRequest(port, CASES[r], 5000);
    out[r] = { value: checkValue(a), header_bytes: a.headerBytes, body_bytes: a.body.length };
  }
  return out;
}

/** Start, /health and route check of one server; the expected table is filled by the first
 * good check. Returns { h, check, bad: null | { kind: 'FAILED' | 'REFUSED', why } }. */
async function startAndCheck(o, srv, cpus, port, tag, routes, expected) {
  const h = await startServer(srv, { port, cpus, env: o.envMap, logFile: path.join(o.work, `${tag}.log`), startTimeoutS: o.startTimeout });
  if (!h.ok) return { h, check: null, bad: { kind: 'FAILED', why: h.why } };
  let check;
  try {
    check = await checkRoutes(port, routes);
  } catch (e) {
    return { h, check: null, bad: { kind: 'FAILED', why: `route check: ${e.message}` } };
  }
  for (const r of routes) {
    expected[r] ??= check[r].value;
    if (check[r].value !== expected[r]) return { h, check, bad: { kind: 'REFUSED', why: `${r}: ${check[r].value}, want ${expected[r]}` } };
  }
  return { h, check, bad: null };
}

export async function cmdRounds(o) {
  mkdirSync(o.work, { recursive: true });
  const servers = o.server.map(parseServer);
  if (servers.length !== 2 || servers[0].name === servers[1].name) throw new UsageError('rounds needs 2 --server values with 2 names (A, then B)');
  const routes = parseRoutes(o.routes);
  const rows = o.row.map(parseRow);
  if (!CPUS_RE.test(o.clientCpus)) throw new UsageError(`--client-cpus: bad cpu list ${o.clientCpus}`);
  o.envMap = parseEnv(o.env);
  const notes = [];
  if (!haveTaskset()) notes.push('NOTE no taskset on this host: no cpu pin');
  if (procTicks(process.pid) === null) notes.push('NOTE no /proc on this host: CPU and memory are null');
  for (const n of notes) log(n);
  const expected = {};
  const refused = {};
  const failed = [];
  const samples = [];
  let port = o.portBase;
  const plan = roundSchedule(rows.map((r) => r.name), routes, servers.map((s) => s.name), o.rounds);
  let i = 0;
  for (const p of plan) {
    i++;
    const row = rows.find((r) => r.name === p.row);
    const srv = servers.find((s) => s.name === p.server);
    if (p.server in refused) continue;
    port = await freePort(port + 1);
    const tag = `${p.row}-r${p.round + 1}-${p.route}-${p.server}`;
    log(`${i}/${plan.length} ${tag} port ${port}`);
    const { h, check, bad } = await startAndCheck(o, srv, row.cpus, port, tag, routes, expected);
    if (bad) {
      await stopServer(h);
      if (bad.kind === 'REFUSED') refused[p.server] = `${tag}: ${bad.why}`;
      else failed.push({ ...p, why: bad.why });
      continue;
    }
    const spec = CASES[p.route];
    const warm = await runOha(o, port, spec, o.warm, path.join(o.work, `${tag}-warm.json`));
    let why = warm.status === 0 ? null : `oha warm-up: exit ${warm.timedOut ? 'time limit' : (warm.status ?? warm.signal)}: ${warm.stderr.trim().slice(-300)}`;
    let m = null;
    let t0 = null;
    let t1 = null;
    let mem = { vmhwm_kb: null, vmrss_kb: null };
    let ohaRun = null;
    if (!why) {
      t0 = procTicks(h.pid);
      ohaRun = await runOha(o, port, spec, o.measure, path.join(o.work, `${tag}.json`));
      t1 = procTicks(h.pid);
      mem = procMem(h.pid);
      if (ohaRun.status !== 0) why = `oha: exit ${ohaRun.timedOut ? 'time limit' : (ohaRun.status ?? ohaRun.signal)}: ${ohaRun.stderr.trim().slice(-300)}`;
      else {
        try {
          m = parseOha(JSON.parse(readFileSync(path.join(o.work, `${tag}.json`), 'utf8')));
        } catch (e) {
          why = e.message;
        }
      }
    }
    if (!why && h.exited) why = `the server ended (${h.exited.code ?? h.exited.signal}) during the run`;
    const stop = await stopServer(h);
    if (why) {
      failed.push({ ...p, why });
      continue;
    }
    const tck = clkTck();
    samples.push({
      ...p,
      port,
      ...m,
      cpu_s: t0 !== null && t1 !== null ? (t1 - t0) / tck : null,
      oha_cpu_s: ohaRun.ticks !== null ? ohaRun.ticks / tck : null,
      ...mem,
      header_bytes: check[p.route].header_bytes,
      check_body_bytes: check[p.route].body_bytes,
      stop,
    });
  }
  return {
    schema: SCHEMA,
    kind: 'rounds',
    servers: servers.map((s) => ({ name: s.name, argv: s.argv.map((a, k) => (k === 0 ? path.basename(a) : a)) })),
    routes,
    rows,
    client_cpus: o.clientCpus,
    conns: o.conns,
    warm_s: o.warm,
    measure_s: o.measure,
    rounds: o.rounds,
    env: o.envMap,
    taskset: haveTaskset(),
    notes,
    expected,
    refused,
    failed,
    samples,
  };
}

/** Why a hello run gives no number, or null: the hello req/s must come from answers only (oha
 * 1.17.0 counts failed requests in requestsPerSec), so any error or no answer is a FAILED run. */
export function helloProblem(m) {
  if (m.socket > 0 || m.non2xx > 0 || m.deadline > 0) return `errors: socket ${m.socket}, non-2xx ${m.non2xx}, deadline ${m.deadline} (a hello run must have none)`;
  if (!(m.responses > 0) || !(Number.isFinite(m.rps) && m.rps > 0)) return `no answers (responses ${m.responses}, req/s ${m.rps})`;
  return null;
}

/** The workers of a capacity run with no cpu pin. */
const WORKERS_NO_PIN = 4;

/** The hello server alone (o.cmd): kfloor = 1 runtime on 1 cpu; capacity = one worker per cpu. */
export async function cmdHello(o) {
  const kind = o.cmd;
  const serverCpus = cpuList(o.cpus);
  const clientCpus = cpuList(o.clientCpus);
  if (kind === 'kfloor' && serverCpus && serverCpus.length !== 1) throw new UsageError(`kfloor: --cpus wants 1 cpu or none, got ${o.cpus}`);
  if (kind === 'capacity' && serverCpus && serverCpus.length < 2) throw new UsageError(`capacity: --cpus wants at least 2 cpus or none, got ${o.cpus}`);
  const both = serverCpus && clientCpus ? serverCpus.filter((c) => clientCpus.includes(c)) : [];
  if (both.length) throw new UsageError(`${kind}: cpu ${both.join(',')} is in --cpus and in --client-cpus`);
  const workers = kind === 'capacity' ? (serverCpus ? serverCpus.length : WORKERS_NO_PIN) : null;
  mkdirSync(o.work, { recursive: true });
  o.envMap = {};
  const srv = { name: 'hello', argv: workers === null ? [o.hello] : [o.hello, `--workers=${workers}`] };
  const expected = {};
  const failed = [];
  const samples = [];
  let refused = null;
  let port = o.portBase;
  for (let r = 0; r < o.rounds && !refused; r++) {
    port = await freePort(port + 1);
    const tag = `hello-r${r + 1}`;
    log(`${kind} ${r + 1}/${o.rounds} port ${port}`);
    const { h, check, bad } = await startAndCheck(o, srv, o.cpus, port, tag, ['HR1'], expected);
    if (bad) {
      await stopServer(h);
      if (bad.kind === 'REFUSED') refused = bad.why;
      else failed.push({ round: r, why: bad.why });
      continue;
    }
    const warm = await runOha(o, port, CASES.HR1, o.warm, path.join(o.work, `${tag}-warm.json`));
    let why = warm.status === 0 ? null : `oha warm-up: exit ${warm.status ?? warm.signal}`;
    let m = null;
    let t0 = null;
    let t1 = null;
    let clientUse = null;
    if (!why) {
      t0 = procTicks(h.pid);
      const run = await runOha(o, port, CASES.HR1, o.measure, path.join(o.work, `${tag}.json`));
      t1 = procTicks(h.pid);
      clientUse = run.cpu_use;
      if (run.status !== 0) why = `oha: exit ${run.timedOut ? 'time limit' : (run.status ?? run.signal)}`;
      else {
        try {
          m = parseOha(JSON.parse(readFileSync(path.join(o.work, `${tag}.json`), 'utf8')));
          why = helloProblem(m);
        } catch (e) {
          why = e.message;
        }
      }
    }
    await stopServer(h);
    if (why) {
      failed.push({ round: r, why });
      continue;
    }
    const cpu = t0 !== null && t1 !== null ? (t1 - t0) / clkTck() : null;
    samples.push({ round: r, ...m, cpu_s: cpu, cpu_use: cpu !== null && m.total_s > 0 ? cpu / m.total_s : null, client_cpu_use: clientUse, header_bytes: check.HR1.header_bytes });
  }
  return { schema: SCHEMA, kind, hello: path.basename(o.hello), workers, cpus: o.cpus, client_cpus: o.clientCpus, conns: o.conns, warm_s: o.warm, measure_s: o.measure, rounds: o.rounds, expected, refused, failed, samples };
}

export async function cmdCheck(o) {
  const work = o.work ?? mkdtempSync(path.join(tmpdir(), 'n0-check-'));
  mkdirSync(work, { recursive: true });
  o.work = work;
  o.envMap = parseEnv(o.env);
  const routes = parseRoutes(o.routes);
  const servers = o.server.map(parseServer);
  const expected = {};
  const lines = [];
  let bad = 0;
  let port = o.portBase;
  for (const srv of servers) {
    port = await freePort(port + 1);
    const res = await startAndCheck(o, srv, 'none', port, `check-${srv.name}`, routes, expected);
    const stop = await stopServer(res.h);
    if (res.bad) {
      bad++;
      lines.push(`n0 check ${srv.name}: ${res.bad.kind} ${res.bad.why} (log ${path.join(work, `check-${srv.name}.log`)})`);
    } else {
      for (const r of routes) lines.push(`n0 check ${srv.name} ${r}: ${res.check[r].value} (head ${res.check[r].header_bytes} B)`);
      lines.push(`n0 check ${srv.name}: ok (stop: ${stop})`);
    }
  }
  return { bad, text: lines.join('\n') + '\n' };
}

// ---- summary ----

/** The order-statistic interval of the median of any sample (stats.mjs medianRanks). */
export function medianInterval(xs) {
  const s = sorted(xs);
  const ranks = medianRanks(s.length);
  return { n: s.length, median: s.length ? median(s) : null, interval: ranks && [s[ranks[0] - 1], s[ranks[1] - 1]] };
}

/** The sample of the median round of a list (by req/s; the lower middle for an even n). */
function medianRound(list) {
  if (!list.length) return null;
  const s = [...list].sort((x, y) => x.rps - y.rps);
  return s[(s.length - 1) >> 1];
}

const medOf = (xs) => {
  const v = xs.filter((x) => x !== null && x !== undefined && Number.isFinite(x));
  return v.length ? median(v) : null;
};

export function sideStats(list) {
  const mr = medianRound(list);
  return {
    n: list.length,
    rps: medianInterval(list.map((s) => s.rps)),
    non2xx: list.reduce((a, s) => a + s.non2xx, 0),
    socket: list.reduce((a, s) => a + s.socket, 0),
    deadline: list.reduce((a, s) => a + s.deadline, 0),
    p50_ms: mr ? mr.p50_ms : null,
    p99_ms: mr ? mr.p99_ms : null,
    vmhwm_kb: medOf(list.map((s) => s.vmhwm_kb)),
    cpu_s_per_1000: medOf(list.map((s) => (s.cpu_s === null || !s.responses ? null : s.cpu_s / (s.responses / 1000)))),
    cpu_us_per_req: medOf(list.map((s) => (s.cpu_s === null || !s.responses ? null : (s.cpu_s * 1e6) / s.responses))),
    bytes_per_response: list.length ? list[0].header_bytes + list[0].check_body_bytes : null,
  };
}

export const VOID_WORD = 'void (IQR above 5%: the host was not quiet; run again, P10)';

/** The R40 3.7 word of one cell. a.failed and b.failed: the FAILED runs of each side. */
export function cellWord({ refused, a, b, v }) {
  if (refused) return 'refused';
  if (a.failed > 0 || b.failed > 0) return 'fail (FAILED runs)';
  if (a.non2xx > 0 || b.non2xx > 0) return 'fail (non-2xx)';
  if (a.socket > 0 || b.socket > 0) return 'fail (socket errors)';
  if (v.side === 'insufficient data') return 'insufficient data';
  if (v.void) return VOID_WORD;
  return v.side === 'above' ? 'pass' : v.side === 'marginal' ? 'marginal' : 'below';
}

export function analyzeRounds(n0, A, B) {
  const names = n0.servers.map((s) => s.name);
  if (!names.includes(A) || !names.includes(B)) throw new UsageError(`--a and --b must be the 2 servers of the file (${names.join(', ')})`);
  const cells = [];
  for (const row of n0.rows) {
    for (const route of n0.routes) {
      const pick = (srv) => n0.samples.filter((s) => s.row === row.name && s.route === route && s.server === srv);
      const la = pick(A);
      const lb = pick(B);
      const byRound = new Map(la.map((s) => [s.round, s]));
      const ratios = lb.filter((s) => byRound.has(s.round)).sort((x, y) => x.round - y.round).map((s) => s.rps / byRound.get(s.round).rps);
      const v = verdict(ratios, 1.0);
      const failedOf = (srv) => n0.failed.filter((x) => x.row === row.name && x.route === route && x.server === srv).length;
      const a = { ...sideStats(la), failed: failedOf(A) };
      const b = { ...sideStats(lb), failed: failedOf(B) };
      const refused = A in n0.refused || B in n0.refused;
      cells.push({ row: row.name, cpus: row.cpus, route, a, b, ratio: v, word: cellWord({ refused, a, b, v }), void: ratios.length > 0 && v.void });
    }
  }
  return cells;
}

/** Which side set the number of a capacity run, from the share of its cpus that each side used
 * (null: not known). Only a full server with a client that is not full proves that the client can do
 * more. When no side is full, the threads or the connections of the client set the number, so it
 * counts as client-limited (the careful reading: only that word leads to another client). */
export function limitOf(clientShare, serverShare) {
  if (clientShare === null || serverShare === null) return 'limit unknown';
  return serverShare >= FULL_USE && clientShare < FULL_USE ? 'server-limited' : 'client-limited';
}

/** The highest server median of the read: both servers, all rows and routes. */
function bestMedian(cells) {
  let best = null;
  for (const c of cells) for (const side of [c.a, c.b]) if (side.rps.median !== null && (best === null || side.rps.median > best)) best = side.rps.median;
  return best;
}

/** The client check and the gate of the read: ok only when the capacity median is at least
 * HEADROOM_MIN x the best server median and no capacity run was FAILED or REFUSED
 * (HTTP-N0-PREREG-4: not ok = no read). */
export function capacityWord(cap, cells) {
  if (!cap) return null;
  const rps = medianInterval(cap.samples.map((s) => s.rps));
  const serverUse = medOf(cap.samples.map((s) => s.cpu_use));
  const clientUse = medOf(cap.samples.map((s) => s.client_cpu_use));
  const serverN = cpuList(cap.cpus)?.length ?? null;
  const clientN = cpuList(cap.client_cpus)?.length ?? null;
  const serverShare = serverUse !== null && serverN ? serverUse / serverN : null;
  const clientShare = clientUse !== null && clientN ? clientUse / clientN : null;
  const limit = limitOf(clientShare, serverShare);
  const best = bestMedian(cells);
  const x = rps.median !== null && best ? rps.median / best : null;
  const failed = cap.failed?.length ?? 0;
  const good = !cap.refused && !failed;
  const out = { x, limit, rps, best, workers: cap.workers, serverN, clientN, serverUse, clientUse, serverShare, clientShare, failed, maxRead: good && rps.median !== null ? rps.median / HEADROOM_MIN : null };
  const no = (word) => ({ ...out, ok: false, word });
  if (cap.refused) return no(`CLIENT CAPACITY REFUSED (${cap.refused}): no read`);
  if (failed) return no(`CLIENT CAPACITY FAIL (${failed} FAILED run${failed > 1 ? 's' : ''}: errors or no answers): no read (the job ends rc 1)`);
  if (x === null) return no('CLIENT CAPACITY NO DATA: no read');
  if (x >= HEADROOM_MIN) return { ...out, ok: true, word: `client ok (x${x.toFixed(2)}, ${limit})` };
  if (limit === 'client-limited') return no(`CLIENT CAPACITY FAIL (x${x.toFixed(2)} < ${HEADROOM_MIN}, client-limited): no read (the job ends rc 1); next step: a wrk 4.1.0 client, a new kit change, job and row (R40 3.7)`);
  return no(`CLIENT CAPACITY NOT SHOWN (x${x.toFixed(2)} < ${HEADROOM_MIN}, ${limit}): no read (the job ends rc 1); the client is not shown to be the limit: more server cpus, a new job and row`);
}

/** The k_floor input of cp0 from a kfloor file (no gate of the read): ok when it has a number and no
 * run was FAILED or REFUSED. */
export function kFloorOf(kf) {
  if (!kf) return null;
  const hello = medianInterval(kf.samples.map((s) => s.rps));
  const failed = kf.failed?.length ?? 0;
  const us = hello.median ? 1e6 / hello.median : null;
  return { ok: !kf.refused && !failed && us !== null, hello, us, use: medOf(kf.samples.map((s) => s.cpu_use)), failed };
}

/** One line per FAILED or REFUSED run of a kfloor or capacity file. */
const helloReasons = (file) => (file ? [...(file.failed ?? []).map((x) => `  ${file.kind} run ${x.round + 1}: FAILED: ${x.why}`), ...(file.refused ? [`  ${file.kind}: REFUSED: ${file.refused}`] : [])] : []);

const f = (x, d = 2) => (x === null || x === undefined ? '-' : x.toFixed(d));
const k = (x) => (x === null || x === undefined ? '-' : Math.round(x).toString());

export function summarize({ meta = [], n0, kfloor = null, capacity = null, A, B }) {
  if (!n0 || n0.schema !== SCHEMA || n0.kind !== 'rounds') throw new Error(`--n0: not a ${SCHEMA} rounds file`);
  for (const [kind, file] of [['kfloor', kfloor], ['capacity', capacity]]) if (file && (file.schema !== SCHEMA || file.kind !== kind)) throw new Error(`--${kind}: not a ${SCHEMA} ${kind} file`);
  const cells = analyzeRounds(n0, A, B);
  const cw = capacityWord(capacity, cells);
  const kf = kFloorOf(kfloor);
  const covered = cw && cw.maxRead !== null && kf?.ok ? cw.maxRead >= kf.hello.median : null;
  const aa = n0.servers.every((s) => s.argv.join(' ') === n0.servers[0].argv.join(' '));
  const L = [];
  L.push(`HTTP-N0 summary (${SCHEMA}): every number is ${LABEL}`);
  for (const m of meta) L.push(`meta: ${m}`);
  L.push(`A = ${A}, B = ${B}: ${n0.servers.map((s) => `${s.name}=${s.argv.join(',')}`).join(' ')}${aa ? ' (an A/A run: the words show the band of the method; information)' : ''}`);
  L.push(`rows ${n0.rows.map((r) => `${r.name}=${r.cpus}`).join(' ')}; client ${n0.client_cpus}; -c ${n0.conns}; warm-up ${n0.warm_s} s, measure ${n0.measure_s} s; ${n0.rounds} paired rounds; env ${Object.entries(n0.env).map(([a, b]) => `${a}=${b}`).join(' ') || '-'}`);
  for (const n of n0.notes) L.push(n);
  L.push(`REFUSED: ${Object.keys(n0.refused).length ? Object.entries(n0.refused).map(([a, b]) => `${a} (${b})`).join('; ') : 'none'}`);
  L.push(`FAILED runs: ${n0.failed.length || 'none'}`);
  for (const x of n0.failed) L.push(`  ${x.row} round ${x.round + 1} ${x.route} ${x.server}: ${x.why}`);
  L.push('');
  L.push('per row and route: req/s median [interval] n of A and B; B / A median [interval] n, IQR; the R40 3.7 word');
  for (const c of cells) {
    const iv = (m) => (m.median === null ? 'no data' : `${k(m.median)} [${m.interval ? `${k(m.interval[0])}-${k(m.interval[1])}` : 'no interval'}] n=${m.n}`);
    const r = c.ratio;
    const rt = r.median === null || r.n === 0 ? 'no data' : `${f(r.median, 4)} [${r.interval ? `${f(r.interval[0], 4)}-${f(r.interval[1], 4)}` : 'no interval'}] n=${r.n} iqr ${f(r.iqrPct, 1)}%`;
    L.push(`  ${c.row} ${c.route}: A ${iv(c.a.rps)}; B ${iv(c.b.rps)}; B/A ${rt}: ${c.word}${c.void && c.word !== VOID_WORD ? ' VOID' : ''}`);
    for (const [nm, s] of [['A', c.a], ['B', c.b]]) {
      L.push(`      ${nm}: p50 ${f(s.p50_ms, 3)} ms, p99 ${f(s.p99_ms, 3)} ms (median round); VmHWM ${s.vmhwm_kb === null ? '-' : `${(s.vmhwm_kb / 1024).toFixed(1)} MiB`}; CPU ${f(s.cpu_s_per_1000, 4)} s per 1,000 requests; ${s.bytes_per_response ?? '-'} B per response; non-2xx ${s.non2xx}, socket errors ${s.socket}, deadline ${s.deadline}, FAILED runs ${s.failed}`);
    }
  }
  const reasons = [...helloReasons(capacity), ...helloReasons(kfloor)];
  if (cw || kf) L.push('');
  if (cw) {
    const side = (name, use, n, share) => `${name} ${f(use)} of ${n ?? '-'} (${f(share)})`;
    L.push(`client capacity: oha on cpus ${capacity.client_cpus} reached ${k(cw.rps.median)} req/s n=${cw.rps.n} against hello with ${cw.workers} workers on cpus ${capacity.cpus}; CPU use ${side('client', cw.clientUse, cw.clientN, cw.clientShare)}, ${side('server', cw.serverUse, cw.serverN, cw.serverShare)}: ${cw.limit}; best server median ${k(cw.best)} req/s: ${cw.word}`);
    L.push(`  this client supports up to ${k(cw.maxRead)} req/s in one cell (capacity / ${HEADROOM_MIN}); one-thread ceiling (hello on 1 core) ${k(kf?.hello.median)} req/s: ${covered === null ? 'not known' : covered ? 'covered' : 'not covered'}`);
  }
  if (kf) L.push(`k_floor input: hello on 1 core (cpu ${kfloor.cpus}) ${k(kf.hello.median)} req/s n=${kf.hello.n} (CPU use ${f(kf.use, 3)} of 1 core): k_floor ${f(kf.us, 3)} us (cp0 only; not a client check)`);
  L.push(...reasons);
  const json = {
    schema: SCHEMA,
    kind: 'summary',
    label: LABEL,
    meta,
    a: A,
    b: B,
    aa,
    rows: n0.rows,
    routes: n0.routes,
    refused: n0.refused,
    failed: n0.failed,
    cells,
    client_capacity: cw && {
      word: cw.word,
      ok: cw.ok,
      x: cw.x,
      limit: cw.limit,
      rps: cw.rps,
      workers: cw.workers,
      server_cpus: capacity.cpus,
      client_cpus: capacity.client_cpus,
      server_cpu_use: cw.serverUse,
      client_cpu_use: cw.clientUse,
      server_share: cw.serverShare,
      client_share: cw.clientShare,
      best_rps: cw.best,
      max_read_rps: cw.maxRead,
      one_thread_covered: covered,
      failed_runs: cw.failed,
    },
    k_floor: kf && { ok: kf.ok, hello_rps: kf.hello, cpu_use: kf.use, us: kf.us, failed_runs: kf.failed },
  };
  return { text: L.join('\n') + '\n', json };
}

// ---- cp0 ----

export function hostOf(meta) {
  const line = (meta ?? []).find((m) => /^host[ :=]/.test(m));
  return line ? line.slice(5).trim() : null;
}

export function cp0({ b0, n0, b0Cell = 'ep9rt-shim', row = '1core' }) {
  if (!b0 || b0.schema !== 'ep9-httpb0/v1' || b0.kind !== 'summary') throw new Error('--b0: not an ep9-httpb0/v1 summary file');
  if (!n0 || n0.schema !== SCHEMA || n0.kind !== 'summary') throw new Error(`--n0: not a ${SCHEMA} summary file`);
  const hb = hostOf(b0.meta);
  const hn = hostOf(n0.meta);
  if (hb === null || hn === null) throw new Error(`cp0: each input needs a "host" meta line (b0: ${hb ?? 'none'}, n0: ${hn ?? 'none'})`);
  if (hb !== hn) throw new Error(`cp0: the inputs are of 2 hosts (b0: ${hb}, n0: ${hn})`);
  if (n0.client_capacity?.ok !== true) throw new Error(`cp0: the N0 client capacity is not ok (${n0.client_capacity?.word ?? 'none'}): no CP-0 (HTTP-N0-PREREG-4)`);
  if (n0.k_floor?.ok !== true || !(n0.k_floor.hello_rps?.median > 0)) throw new Error(`cp0: the N0 k_floor run is not ok (${n0.k_floor ? 'a FAILED, REFUSED or empty run of hello on 1 core' : 'none'}): no CP-0 (HTTP-N0-PREREG-4)`);
  const kFloor = 1e6 / n0.k_floor.hello_rps.median;
  const L = [`CP-0 arithmetic (R40 3.5; D, information; no decision word): host ${hb}; B0 cell ${b0Cell}; N0 row ${row}, A = ${n0.a}; every number is ${LABEL}`];
  L.push(`k_floor = 1e6 / hello median req/s (1 core) = ${f(kFloor, 3)} us`);
  const rows = [];
  for (const route of n0.routes) {
    const c = n0.cells.find((x) => x.row === row && x.route === route);
    // A cell with a fail or refused word has no good A number (errors, FAILED runs): no n.
    const badWord = c && (c.word === 'refused' || c.word.startsWith('fail')) ? c.word : null;
    const nUs = c && !badWord && c.a.rps.median ? 1e6 / c.a.rps.median : null;
    const nCpu = c && !badWord ? c.a.cpu_us_per_req : null;
    const j = b0.us?.[route]?.[b0Cell]?.median ?? null;
    const sum = j !== null ? j + kFloor : null;
    const yes = sum !== null && nUs !== null ? (sum < nUs ? 'yes' : 'no') : 'no data';
    rows.push({ route, n_us: nUs, n_cpu_us: nCpu, j_us: j, k_floor_us: kFloor, j_plus_k_floor_us: sum, below_n: yes });
    if (badWord) L.push(`  ${route}: the N0 cell word is "${badWord}": no n; j + k_floor < n: no data (j ${f(j, 3)} us, k_floor ${f(kFloor, 3)} us)`);
    else L.push(`  ${route}: n ${f(nUs, 3)} us (node CPU ${f(nCpu, 3)} us per request); j ${f(j, 3)} us + k_floor ${f(kFloor, 3)} us = ${f(sum, 3)} us; j + k_floor < n: ${yes} (D, information)`);
  }
  return { text: L.join('\n') + '\n', rows };
}

// ---- command line ----

const LISTS = new Set(['server', 'row', 'env']);
const NUMS = new Set(['conns', 'warm', 'measure', 'rounds', 'port-base', 'start-timeout', 'oha-slack']);
const STRS = new Set(['routes', 'client-cpus', 'oha', 'work', 'out', 'hello', 'cpus', 'meta', 'n0', 'kfloor', 'capacity', 'a', 'b', 'txt', 'json', 'b0', 'b0-cell']);
const camel = (s) => s.replace(/-([a-z0-9])/g, (_, c) => c.toUpperCase());

export function parseArgs(argv) {
  const [cmd, ...rest] = argv;
  const hello = cmd === 'kfloor' || cmd === 'capacity';
  const o = { cmd, server: [], row: [], env: [], conns: 100, warm: hello ? 5 : 10, measure: 15, rounds: hello ? 3 : 10, portBase: 3100, startTimeout: 15, ohaSlack: 30, b0Cell: 'ep9rt-shim', row1: '1core' };
  for (let i = 0; i < rest.length; i++) {
    const a = rest[i];
    if (!a.startsWith('--') || i + 1 >= rest.length) throw new UsageError(`bad argument ${a}`);
    const key = a.slice(2);
    const v = rest[++i];
    if (cmd === 'cp0' && key === 'row') o.row1 = v;
    else if (LISTS.has(key)) o[camel(key)].push(v);
    else if (NUMS.has(key)) {
      if (!/^\d+$/.test(v)) throw new UsageError(`--${key} wants a whole number, got ${v}`);
      o[camel(key)] = Number(v);
    } else if (STRS.has(key)) o[camel(key)] = v;
    else throw new UsageError(`unknown flag --${key}`);
  }
  return o;
}

const need = (o, ...keys) => {
  for (const key of keys) if (o[key] === undefined || (Array.isArray(o[key]) && !o[key].length)) throw new UsageError(`${o.cmd} needs --${key.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`);
};

const readJson = (file) => JSON.parse(readFileSync(file, 'utf8'));

export async function main(argv) {
  const o = parseArgs(argv);
  switch (o.cmd) {
    case 'rounds': {
      need(o, 'server', 'routes', 'row', 'clientCpus', 'oha', 'work', 'out');
      if (o.rounds < 6) throw new UsageError('--rounds must be at least 6 (no 95% interval below)');
      if (o.warm < 1 || o.measure < 1 || o.conns < 1) throw new UsageError('--warm, --measure and --conns must be at least 1');
      if (!existsSync(o.oha)) throw new UsageError(`--oha ${o.oha}: no such file`);
      const out = await cmdRounds(o);
      writeFileSync(o.out, JSON.stringify(out, null, 1) + '\n');
      return Object.keys(out.refused).length || out.failed.length ? 1 : 0;
    }
    case 'kfloor':
    case 'capacity': {
      need(o, 'hello', 'cpus', 'clientCpus', 'oha', 'work', 'out');
      if (o.warm < 1 || o.measure < 1 || o.rounds < 1) throw new UsageError('--warm, --measure and --rounds must be at least 1');
      if (!existsSync(o.oha)) throw new UsageError(`--oha ${o.oha}: no such file`);
      const out = await cmdHello(o);
      writeFileSync(o.out, JSON.stringify(out, null, 1) + '\n');
      return out.refused || out.failed.length ? 1 : 0;
    }
    case 'check': {
      need(o, 'server', 'routes');
      const r = await cmdCheck(o);
      process.stdout.write(r.text);
      return r.bad ? 1 : 0;
    }
    case 'summary': {
      need(o, 'n0', 'a', 'b', 'txt', 'json');
      const meta = o.meta ? readFileSync(o.meta, 'utf8').split('\n').filter((l) => l.trim() !== '') : [];
      const s = summarize({ meta, n0: readJson(o.n0), kfloor: o.kfloor ? readJson(o.kfloor) : null, capacity: o.capacity ? readJson(o.capacity) : null, A: o.a, B: o.b });
      writeFileSync(o.txt, s.text);
      writeFileSync(o.json, JSON.stringify(s.json, null, 1) + '\n');
      process.stdout.write(s.text);
      if (s.json.client_capacity && s.json.client_capacity.ok !== true) {
        process.stderr.write(`n0: the client capacity is not ok, exit 3: ${s.json.client_capacity.word}\n`);
        return 3;
      }
      return 0;
    }
    case 'cp0': {
      need(o, 'b0', 'n0');
      process.stdout.write(cp0({ b0: readJson(o.b0), n0: readJson(o.n0), b0Cell: o.b0Cell, row: o.row1 }).text);
      return 0;
    }
    default:
      throw new UsageError('usage: node n0.mjs rounds | kfloor | capacity | check | summary | cp0 [flags] (see the header)');
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (e) => {
      process.stderr.write(`n0: ${e.message}\n`);
      process.exit(e instanceof UsageError ? 2 : 1);
    },
  );
}
