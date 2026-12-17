#!/usr/bin/env node
// ep9 code (R40 W3-3): the bench app (app.mjs) as a built app, run from its bytecode units. The
// steps of scripts/aot-run-check.sh, which builds ep9 and ep9c and counts instructions:
//
//   node aot-check.mjs build <dist>               app.mjs built by the pinned Rolldown with
//                                                 tools/rolldown-plugin-ep9: 2 chunks (app.js and
//                                                 chunks/hono.js), 2 units in <dist>/.ep9u. The env:
//                                                 EP9C, EP9_ROLLDOWN (third_party/rolldown-npm)
//   node aot-check.mjs check <ep9> <dist> <work>  the built app on node (@hono/node-server), on
//                                                 `ep9 run` and on `ep9 run --unit-dir`: every
//                                                 answer must be the line of EXPECT; with units no
//                                                 file is compiled. Then 3 copies of <dist> with a
//                                                 bad unit of 1 chunk: 1 warning, 1 compile, equal
//                                                 answers
//   node aot-check.mjs serve-node <dist> <port>   the node side (as serve-node.mjs, the built app)
//
// EXPECT is the file of serve-check.mjs: node's answers to 26 requests (/health, the 20 routes, HR1
// to HR5), never written here. Each wait has a limit (30 s for a start, 10 s for an answer); it
// stops only the processes that it started. No time is read. Needs `bash scripts/sync-rolldown.sh`
// and `bash scripts/sync-http-bench.sh npm`.
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { CASES } from './cases.mjs';
import { checkValue, freePort, rawRequest, startServer, stopServer } from './n0.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const EXPECT = path.join(here, '../../../crates/ep9_rt/tests/hono/serve/bench-app.expect');
const CHUNKS = ['app.js', 'chunks/hono.js'];
const START_S = 30;
const ANSWER_MS = 10_000;

async function build(dist) {
  const { EP9C, EP9_ROLLDOWN } = process.env;
  if (!EP9C || !EP9_ROLLDOWN) throw new Error('set EP9C and EP9_ROLLDOWN');
  const load = (file) => import(pathToFileURL(file).href);
  const { rolldown, VERSION } = await load(path.join(EP9_ROLLDOWN, 'node_modules/rolldown/dist/index.mjs'));
  const { default: ep9Units } = await load(path.join(here, '../../rolldown-plugin-ep9/index.mjs'));
  const bundle = await rolldown({ cwd: here, input: { app: 'app.mjs' }, plugins: [ep9Units({ ep9c: EP9C })] });
  const { output } = await bundle.write({
    dir: dist,
    format: 'es',
    entryFileNames: '[name].js',
    chunkFileNames: 'chunks/[name].js',
    // One chunk for hono and one for the app: an import between 2 units.
    codeSplitting: { groups: [{ name: 'hono', test: /node_modules[\\/]hono/ }] },
  });
  await bundle.close();
  // The type of the package that a real app has: with it, node and ep9 need no syntax detection.
  writeFileSync(path.join(dist, 'package.json'), '{ "type": "module" }\n');
  const names = output.map((c) => c.fileName).sort();
  process.stdout.write(`aot-check build: rolldown ${VERSION}: ${output.map((c) => `${c.fileName} ${c.code.length}`).join(', ')}\n`);
  if (names.join() !== CHUNKS.join()) throw new Error(`the build gave ${names}, want ${CHUNKS}`);
  for (const c of CHUNKS) if (!existsSync(path.join(dist, '.ep9u', `${c}.ep9u`))) throw new Error(`no unit of ${c}`);
}

async function serveNode(dist, port) {
  const { serve } = await import('@hono/node-server');
  const { default: app } = await import(pathToFileURL(path.resolve(dist, 'app.js')).href);
  serve({ fetch: app.fetch, port: Number(port), hostname: '127.0.0.1' });
}

const WANT = () =>
  readFileSync(EXPECT, 'utf8')
    .split('\n')
    .filter((l) => l !== '' && !l.startsWith('#'))
    .map((l) => l.split('\t'));

async function check(ep9, dist, work) {
  mkdirSync(work, { recursive: true });
  const want = WANT();
  if (want.length !== 26) throw new Error(`EXPECT has ${want.length} requests, want 26`);
  let bad = 0;
  let next = 5200 + Math.floor(Math.random() * 1000);
  const fail = (text) => {
    bad++;
    process.stdout.write(`AOT-RUN FAIL ${text}\n`);
  };

  /** Runs the server `argv`, asks every request; gives the lines that it wrote. `argv` gets the
   * port as a last argument (n0.mjs); `ep9 run` takes it from the env PORT. */
  const side = async (name, argv) => {
    const port = await freePort(next);
    next = port + 1;
    const logFile = path.join(work, `${name}.log`);
    rmSync(logFile, { force: true });
    const env = { NODE_ENV: 'production', PORT: String(port) };
    const h = await startServer({ name, argv }, { port, cpus: 'none', env, logFile, startTimeoutS: START_S });
    let equal = 0;
    try {
      if (!h.ok) fail(`${name}: ${h.why}`);
      for (const [req, method, p, body, ...value] of h.ok ? want : []) {
        const spec = { method, path: p, body: body === '-' ? null : body, contentType: CASES[req]?.contentType ?? null };
        const got = await rawRequest(port, spec, ANSWER_MS).then(checkValue, (e) => `no answer: ${e.message}`);
        if (got === value.join('\t')) equal++;
        else fail(`${name} ${req}\n  got  ${got}\n  want ${value.join('\t')}`);
      }
    } finally {
      await stopServer(h);
    }
    const lines = readFileSync(logFile, 'utf8').split(/\r?\n/).filter((l) => l !== '');
    const stat = (key) => lines.findLast((l) => l.startsWith(`load-stats: ${key} `))?.split(' ').at(-1) ?? 'none';
    const units = [...new Set(lines.filter((l) => l.startsWith('load-stats: unit ')).map((l) => l.slice(17)))].sort();
    const warnings = lines.filter((l) => l.startsWith('warning: '));
    process.stdout.write(
      `AOT-RUN ${name}: ${equal} of ${want.length} answers equal; compiles ${stat('compiles')}; string-compiles ` +
        `${stat('string-compiles')}; host-compiles ${stat('host-compiles')}; units ${units.join(', ') || 'none'}; warnings ${warnings.length}\n`,
    );
    for (const w of warnings) process.stdout.write(`  ${w}\n`);
    if (equal !== want.length) process.stdout.write(`  the log of ${name}:\n${lines.slice(-40).join('\n')}\n`);
    return { lines, stat, units: units.join(', '), warnings };
  };
  const run = (dir, ...flags) => [ep9, 'run', ...flags, path.join(dir, 'app.js')];
  const withUnits = (dir) => run(dir, '--load-stats', '--unit-dir', path.join(dir, '.ep9u'));

  await side('node', [process.execPath, fileURLToPath(import.meta.url), 'serve-node', dist]);

  const plain = await side('ep9', run(dist));
  if (plain.lines.length !== 1) fail(`ep9: a run with no flag wrote ${plain.lines.length} lines, want the listen line only`);
  const text = await side('ep9-stats', run(dist, '--load-stats'));
  if (text.stat('compiles') !== '2') fail(`ep9-stats: compiles ${text.stat('compiles')}, want 2`);

  // The last stats are after the last request: what comes after the first turn gives its line at
  // once, so a later compile would show.
  const units = await side('ep9-units', withUnits(dist));
  if (units.stat('compiles') !== '0') fail(`ep9-units: compiles ${units.stat('compiles')}, want 0`);
  if (units.units !== 'load app.js, load chunks/hono.js') fail(`ep9-units: units ${units.units}`);
  if (units.warnings.length !== 0) fail('ep9-units: a warning');

  const unit = (dir) => path.join(dir, '.ep9u/chunks/hono.js.ep9u');
  const broken = {
    stale: (dir) => writeFileSync(path.join(dir, 'chunks/hono.js'), `${readFileSync(path.join(dir, 'chunks/hono.js'), 'utf8')}\n// changed\n`),
    missing: (dir) => rmSync(unit(dir)),
    'load-error': (dir) => {
      const bytes = readFileSync(unit(dir));
      bytes[bytes.length >> 1] ^= 0x10;
      writeFileSync(unit(dir), bytes);
    },
  };
  for (const [outcome, change] of Object.entries(broken)) {
    const copy = path.join(work, `dist-${outcome}`);
    rmSync(copy, { recursive: true, force: true });
    cpSync(dist, copy, { recursive: true });
    change(copy);
    const name = `ep9-${outcome}`;
    const got = await side(name, withUnits(copy));
    if (got.stat('compiles') !== '1') fail(`${name}: compiles ${got.stat('compiles')}, want 1`);
    if (got.units !== `load app.js, ${outcome} chunks/hono.js`) fail(`${name}: units ${got.units}`);
    const start = `warning: chunks/hono.js: bytecode unit not used (${outcome}: `;
    if (got.warnings.length !== 1 || !got.warnings[0].startsWith(start)) fail(`${name}: want 1 warning ${start}`);
  }
  return bad === 0 ? 0 : 1;
}

const [cmd, ...args] = process.argv.slice(2);
try {
  if (cmd === 'build' && args.length === 1) await build(path.resolve(args[0]));
  else if (cmd === 'serve-node' && args.length === 2) await serveNode(args[0], args[1]);
  else if (cmd === 'check' && args.length === 3) process.exit(await check(...args.map((a) => path.resolve(a))));
  else throw new Error('usage: aot-check.mjs build <dist> | check <ep9> <dist> <work> | serve-node <dist> <port>');
} catch (e) {
  process.stderr.write(`aot-check: ${e.stack ?? e}\n`);
  process.exit(2);
}
