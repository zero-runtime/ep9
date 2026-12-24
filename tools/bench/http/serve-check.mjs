#!/usr/bin/env node
// ep9 code (R40 W4-4): the answers of the bench app (app.mjs) from 3 servers, route by route:
//   node      serve-node.mjs: @hono/node-server 2.1.13 (the reference, MD-3)
//   ep9       ep9rt serve-ep9.mjs: Ep9.serve
//   ep9-port  ep9rt --port <n> app.mjs: the default-export rule (MD-8)
// The requests are /health, the 20 routes of app.mjs and HR1 to HR5 (cases.mjs). The value of one
// answer is checkValue of n0.mjs: the status, the Content-Type, the sorted set of header names (but
// date, connection, keep-alive, content-length, transfer-encoding) and the body bytes.
//
//   node serve-check.mjs --ep9rt <path> [--work DIR]   every server must give the values of EXPECT
//   node serve-check.mjs --write [--work DIR]          writes EXPECT from the node server only; it
//                                                      refuses a node other than v24.22.1 (MD-3)
//
// EXPECT is crates/ep9_rt/tests/hono/serve/bench-app.expect; test E20 of crates/ep9_rt/tests/serve.rs
// reads it too. One line per request, 5 fields with a tab between them:
//   <name> <method> <path> <request body, or -> <value>
// Each wait has a limit (30 s for a start, 10 s for an answer); it stops only the processes that it
// started. No time is read. Needs `bash scripts/sync-http-bench.sh npm`.
import { spawn } from 'node:child_process';
import { closeSync, mkdirSync, mkdtempSync, openSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { CASES } from './cases.mjs';
import { checkValue, freePort, rawRequest, startServer, stopServer } from './n0.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const EXPECT = path.join(here, '../../../crates/ep9_rt/tests/hono/serve/bench-app.expect');
const NODE_PIN = 'v24.22.1';
const START_S = 30;
const ANSWER_MS = 10_000;

const get = (p) => ({ name: p, method: 'GET', path: p, body: null, contentType: null });
const other = (method, p) => ({ name: `${method} ${p}`, method, path: p, body: null, contentType: null });

/** /health, the 20 routes of app.mjs in its order, HR1 to HR5. */
export const REQUESTS = [
  get('/health'),
  get('/user'),
  get('/user/comments'),
  get('/user/avatar'),
  get('/user/lookup/username/hey'),
  get('/user/lookup/email/hey@example.com'),
  get('/event/abcd1234'),
  get('/event/abcd1234/comments'),
  other('POST', '/event/abcd1234/comment'),
  get('/map/tokyo/events'),
  get('/status'),
  get('/very/deeply/nested/route/hello/there'),
  get('/static/index.html'),
  get('/posts'),
  get('/posts/7'),
  other('PUT', '/posts/7'),
  other('DELETE', '/posts/7'),
  get('/posts/7/comments'),
  other('POST', '/posts/7/comments'),
  get('/api/v1/items/42'),
  get('/api/v1/search?q=ep9'),
  ...Object.entries(CASES).map(([name, c]) => ({ name, ...c })),
];

const lineOf = (r, value) => [r.name, r.method, r.path, r.body ?? '-', value].join('\t');

/** The server `argv` with its port inside (ep9-port), in the handle form of n0.mjs startServer. */
async function startOwn(argv, port, env, logFile) {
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
  while (Date.now() - t0 < START_S * 1000) {
    if (h.exited) {
      h.why = `the server ended (${h.exited.code ?? h.exited.signal}) before it answered /health`;
      return h;
    }
    const a = await rawRequest(port, { method: 'GET', path: '/health', body: null }, 1000).catch(() => null);
    if (a && a.status === 200) {
      h.ok = true;
      return h;
    }
    await new Promise((r) => setTimeout(r, 50));
  }
  h.why = `no 200 on /health in ${START_S} s`;
  return h;
}

/** Runs `start` and asks every request: a map from the request name to its value. */
async function answers(name, start, logFile) {
  const h = await start();
  const out = new Map();
  try {
    if (!h.ok) throw new Error(`${name}: ${h.why}`);
    for (const r of REQUESTS) {
      try {
        out.set(r.name, checkValue(await rawRequest(h.port, r, ANSWER_MS)));
      } catch (e) {
        throw new Error(`${name} ${r.name}: ${e.message}`);
      }
    }
    return out;
  } catch (e) {
    process.stderr.write(`serve-check: the log of ${name}:\n${readFileSync(logFile, 'utf8').split('\n').slice(-40).join('\n')}\n`);
    throw e;
  } finally {
    await stopServer(h);
  }
}

async function main(argv) {
  const opt = { write: false, ep9rt: null, work: null };
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--write') opt.write = true;
    else if (argv[i] === '--ep9rt' && i + 1 < argv.length) opt.ep9rt = path.resolve(argv[++i]);
    else if (argv[i] === '--work' && i + 1 < argv.length) opt.work = argv[++i];
    else throw new Error(`bad argument ${argv[i]}`);
  }
  if (opt.write === (opt.ep9rt !== null)) throw new Error('give --write, or --ep9rt <path>');
  const work = opt.work ?? mkdtempSync(path.join(tmpdir(), 'serve-check-'));
  mkdirSync(work, { recursive: true });
  const env = { NODE_ENV: 'production' };
  let next = 4100 + Math.floor(Math.random() * 1000);
  const run = async (name, argv0, own) => {
    const port = await freePort(next);
    next = port + 1;
    const logFile = path.join(work, `${name}.log`);
    const start = async () => {
      const h = own
        ? await startOwn(argv0(port), port, env, logFile)
        : await startServer({ name, argv: argv0(port) }, { port, cpus: 'none', env, logFile, startTimeoutS: START_S });
      h.port = port;
      return h;
    };
    return answers(name, start, logFile);
  };
  const node = () => run('node', () => [process.execPath, path.join(here, 'serve-node.mjs')], false);

  if (opt.write) {
    if (process.version !== NODE_PIN) throw new Error(`--write needs node ${NODE_PIN} (MD-3), this is ${process.version}`);
    const got = await node();
    const head = [
      '# The answers of node v24.22.1 with @hono/node-server 2.1.13 to the bench app bench-app.mjs (a copy of',
      '# tools/bench/http/app.mjs, hono 5.0.3). Written by `node tools/bench/http/serve-check.mjs --write`;',
      '# never from ep9. Fields, with a tab between them: name, method, path, request body (or -), value.',
    ];
    writeFileSync(EXPECT, [...head, ...REQUESTS.map((r) => lineOf(r, got.get(r.name)))].join('\n') + '\n');
    process.stdout.write(`serve-check: wrote ${REQUESTS.length} answers of node ${process.version}\n`);
    return 0;
  }

  const want = readFileSync(EXPECT, 'utf8').split('\n').filter((l) => l !== '' && !l.startsWith('#'));
  const sides = [
    ['node', await node()],
    ['ep9', await run('ep9', () => [opt.ep9rt, path.join(here, 'serve-ep9.mjs')], false)],
    ['ep9-port', await run('ep9-port', (port) => [opt.ep9rt, '--port', String(port), path.join(here, 'app.mjs')], true)],
  ];
  let bad = 0;
  for (const [name, got] of sides) {
    const have = REQUESTS.map((r) => lineOf(r, got.get(r.name)));
    if (have.length !== want.length) {
      bad++;
      process.stdout.write(`serve-check ${name}: FAIL ${have.length} requests, the expect file has ${want.length}\n`);
      continue;
    }
    let diff = 0;
    for (let i = 0; i < have.length; i++) {
      if (have[i] === want[i]) continue;
      diff++;
      process.stdout.write(`serve-check ${name}: FAIL ${REQUESTS[i].name}\n  got  ${have[i]}\n  want ${want[i]}\n`);
    }
    bad += diff;
    process.stdout.write(`serve-check ${name}: ${have.length - diff} of ${have.length} answers equal the expect file\n`);
  }
  return bad === 0 ? 0 : 1;
}

main(process.argv.slice(2)).then(
  (code) => process.exit(code),
  (e) => {
    process.stderr.write(`serve-check: ${e.message}\n`);
    process.exit(2);
  },
);
