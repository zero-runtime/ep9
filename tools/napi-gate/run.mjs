// The gate of Node-API: do the suites of node 24.22.1 (test/js-native-api, test/node-api) and our own cases
// pass in `ep9 run`?
//
//   third_party/node-napi-test ─► a copy in --work ─► node-gyp builds each addon ─┐
//   tools/napi-gate/cases ───────────────────────────────────────────────────────┤
//                                                                                 ▼
//                     each test*.js: node (must pass)  and  ep9 run (T0, T1) ─► the table
//
// A test passes if it ends with status 0 and prints what node prints. known-failures.txt has the tests that
// may fail, with the reason.
//
// usage: node tools/napi-gate/run.mjs --ep9 <ep9> [options]     (after scripts/sync-node-napi-test.sh)
//   --work <dir>    where the copy and the addons are (default: target/napi-gate); built addons stay there
//   --only <list>   parts of the names of tests
//   --mode <list>   T0, T1 (--tier=baseline), GC (--gc-stress=<--stress>); default T0
//   --stress <n>    default 200
//   --strict        a line of known-failures.txt whose test passes is an error
//   --jobs <n>      default: the number of processors
//   --node-gyp <f>  node-gyp.js (default: the one of the npm beside this node)
//   --no-build      take the addons that are there
//   --verbose       the output of each test that fails
import { spawn } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { availableParallelism } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '../..');
const { values: o } = parseArgs({
  options: {
    ep9: { type: 'string' },
    work: { type: 'string', default: path.join(root, 'target/napi-gate') },
    only: { type: 'string', default: '' },
    mode: { type: 'string', default: 'T0' },
    stress: { type: 'string', default: '200' },
    strict: { type: 'boolean', default: false },
    jobs: { type: 'string', default: String(availableParallelism()) },
    'node-gyp': { type: 'string' },
    'no-build': { type: 'boolean', default: false },
    verbose: { type: 'boolean', default: false },
  },
});
if (!o.ep9) {
  console.error('usage: node tools/napi-gate/run.mjs --ep9 <ep9> [options]');
  process.exit(2);
}
const ep9 = path.resolve(o.ep9);
const work = path.resolve(o.work);
const only = o.only.split(',').filter(Boolean);
const wanted = (name) => only.length === 0 || only.some((part) => name.includes(part));
const LIMIT = 120_000;

function run(command, args, options = {}) {
  return new Promise((done) => {
    const child = spawn(command, args, { stdio: ['ignore', 'pipe', 'pipe'], ...options });
    let [stdout, stderr] = ['', ''];
    child.stdout.setEncoding('utf8').on('data', (text) => { stdout += text; });
    child.stderr.setEncoding('utf8').on('data', (text) => { stderr += text; });
    const timer = setTimeout(() => child.kill('SIGKILL'), options.limit ?? LIMIT);
    child.on('error', (e) => { stderr += e; });
    child.on('close', (code, signal) => {
      clearTimeout(timer);
      done({ status: code ?? signal, stdout, stderr });
    });
  });
}

/** Runs `f` for each item, `count` at a time; the results are in the order of the items. */
async function each(items, count, f) {
  const results = [];
  let next = 0;
  const one = async () => {
    while (next < items.length) {
      const i = next++;
      results[i] = await f(items[i]);
    }
  };
  await Promise.all(Array.from({ length: count }, one));
  return results;
}

// A test starts itself again with `process.execPath`: in ep9 the command is `ep9 run`. Each copied test loads
// this file first.
const CHILDREN = `'use strict';
if (process.versions.ep9) {
  const children = require('child_process');
  const more = process.env.NAPI_GATE_FLAGS ? process.env.NAPI_GATE_FLAGS.split(' ') : [];
  // ('ep9 run' has no -p)
  const print = (args) => (args[0] === '-p' ? ['-e', 'console.log(' + args[1] + ')', ...args.slice(2)] : args);
  for (const name of ['spawn', 'spawnSync', 'execFile', 'execFileSync']) {
    const first = children[name];
    children[name] = (file, args, ...rest) => first(file,
      file === process.execPath && Array.isArray(args) ? ['run', ...more, ...print(args)] : args, ...rest);
  }
  // (ep9 has no channel between processes, and no test here sends a message)
  children.fork = (file, args = [], options = {}) => children.spawn(process.execPath, [file, ...args],
    { ...options, stdio: Array.isArray(options.stdio) ? options.stdio.filter((s) => s !== 'ipc') : 'inherit' });
}`;

// ---- the copy -----------------------------------------------------------------------------------

const suites = ['js-native-api', 'node-api', 'ep9'];
if (!o['no-build']) {
  const from = path.join(root, 'third_party/node-napi-test/test');
  if (!existsSync(from)) {
    console.error('no third_party/node-napi-test: run scripts/sync-node-napi-test.sh');
    process.exit(2);
  }
  mkdirSync(work, { recursive: true });
  cpSync(from, path.join(work, 'test'), { recursive: true });
  cpSync(path.join(here, 'cases'), path.join(work, 'test/ep9'), { recursive: true });
  // What test/common loads and ep9 does not have (net's setting, the global fetch, util.getCallSites): no test
  // here needs it.
  const common = path.join(work, 'test/common/index.js');
  const text = readFileSync(common, 'utf8');
  const edits = [[/^net\.setDefault.*$/m, ''], [/= net\.getDefault.*$/m, '= 2500;'], [/^ {2}fetch,$/m, ''],
    [/^const \{ inspect, getCallSites \} = /m, 'const { inspect, getCallSites = () => [{}, {}] } = ']];
  writeFileSync(common, edits.reduce((t, [line, to]) => {
    if (!line.test(t)) throw new Error(`test/common/index.js has no line ${line}`);
    return t.replace(line, to);
  }, text));
  const children = path.join(work, 'test/common/ep9-children.js');
  writeFileSync(children, CHILDREN);
  cpSync(path.join(here, 'uv-small.h'), path.join(work, 'test/common/uv-small.h'));
  const load = `require(${JSON.stringify(children)});`;
  for (const suite of suites) {
    for (const file of readdirSync(path.join(work, 'test', suite), { recursive: true })) {
      const at = path.join(work, 'test', suite, file);
      if (/^[^/\\]+[/\\][^/\\]*\.cc?$/.test(file)) {
        const code = readFileSync(at, 'utf8');
        const uv = /^#include [<"]uv\.h[>"]$/m;
        if (uv.test(code)) writeFileSync(at, code.replace(uv, '$&\n#include "../../common/uv-small.h"'));
      }
      if (!/^[^/\\]+[/\\]test[^/\\]*\.js$/.test(file)) continue;
      const code = readFileSync(at, 'utf8');
      const strict = /^'use strict';/m;
      writeFileSync(at, strict.test(code) ? code.replace(strict, `$&${load}`) : load + code);
    }
  }
}

// ---- the addons ---------------------------------------------------------------------------------

const folders = suites.flatMap((suite) => readdirSync(path.join(work, 'test', suite), { withFileTypes: true })
  .filter((e) => e.isDirectory() && existsSync(path.join(work, 'test', suite, e.name, 'binding.gyp')))
  .map((e) => `${suite}/${e.name}`));

/** The node-gyp of the npm that came with this node. */
function gyp() {
  if (o['node-gyp']) return path.resolve(o['node-gyp']);
  const bin = path.dirname(process.execPath);
  const places = [path.join(bin, '../lib/node_modules/npm'), path.join(bin, 'node_modules/npm')];
  const found = places.map((p) => path.join(p, 'node_modules/node-gyp/bin/node-gyp.js')).find(existsSync);
  if (!found) throw new Error(`no node-gyp beside ${process.execPath}`);
  return found;
}

const used = folders.filter((f) => wanted(f) || only.some((part) => part.startsWith(f)));
if (!o['no-build']) {
  const start = Date.now();
  const tool = gyp();
  const env = { ...process.env, npm_config_devdir: path.join(work, 'headers') };
  const headers = await run(process.execPath, [tool, 'install'], { env, cwd: work, limit: 600_000 });
  if (headers.status !== 0) throw new Error(`node-gyp install: ${headers.stderr}`);
  const built = await each(used, Number(o.jobs), async (folder) => {
    const cwd = path.join(work, 'test', folder);
    const r = await run(process.execPath, [tool, 'rebuild'], { env, cwd, limit: 600_000 });
    if (r.status !== 0) console.log(`NOT BUILT ${folder}\n${(r.stdout + r.stderr).slice(-3000)}`);
    return r.status === 0;
  });
  const good = built.filter(Boolean).length;
  console.log(`addons: ${good} of ${used.length} folders built in ${((Date.now() - start) / 1000).toFixed(0)} s`);
}

// ---- the tests ----------------------------------------------------------------------------------

const known = new Map(readFileSync(path.join(here, 'known-failures.txt'), 'utf8').split('\n')
  .filter((line) => line && !line.startsWith('#'))
  .map((line) => {
    const [, name, reason] = /^(\S+)\s+(.+)$/.exec(line) ?? [];
    if (!reason) throw new Error(`known-failures.txt: no reason: ${line}`);
    return [name, reason];
  }));

const tests = used.flatMap((folder) => readdirSync(path.join(work, 'test', folder))
  .filter((file) => /^test.*\.[cm]?js$/.test(file))
  .map((file) => `${folder}/${file.replace(/\.js$/, '')}`))
  .filter(wanted)
  .filter((name) => {
    const skipped = known.get(name)?.startsWith('not run: ');
    if (skipped) console.log(`SKIP   ${name}: ${known.get(name).slice(9)}`);
    return !skipped;
  });

// (ep9 has other flags for the GC, and its own GC finds what these three make V8 find)
const FOREIGN = /^--(gc-interval|gc-global|no-concurrent-array-buffer-sweeping)/;
const env = {
  ...process.env,
  NODE_SKIP_FLAG_CHECK: '1',
  NODE_TEST_KNOWN_GLOBALS: '0',
  NODE_TEST_DIR: path.join(work, 'tmp'),
};
delete env.NODE_OPTIONS;
mkdirSync(env.NODE_TEST_DIR, { recursive: true });

function flagsOf(file) {
  const line = /^\/\/ Flags: (.+)$/m.exec(readFileSync(file, 'utf8'));
  return line ? line[1].trim().split(/\s+/) : [];
}

// Tests that print the order in which their threads ran.
const STATUS_ONLY = new Set(['node-api/test_uv_threadpool_size/test', 'node-api/test_uv_threadpool_size/node-options']);

// Tests that make a million objects, so that the GC of V8 runs: at every 200th one the GC mode ran into the time limit.
const MANY_OBJECTS = new Set(['node-api/test_async_context/test-gcable', 'node-api/test_async_context/test-gcable-callback']);

const MODES = { T0: [], T1: ['--tier=baseline'], GC: [`--gc-stress=${o.stress}`] };
const flagsOfMode = (mode, name) =>
  mode === 'GC' && MANY_OBJECTS.has(name) ? [`--gc-stress=${25 * o.stress}`] : MODES[mode];
const modes = o.mode.split(',');
const rows = await each(tests, Number(o.jobs), async (name) => {
  // (test/common/tmpdir.js: each test has a folder of its own)
  const own = { ...env, TEST_SERIAL_ID: String(tests.indexOf(name) + 1) };
  const base = path.join(work, 'test', name);
  const file = existsSync(`${base}.js`) ? `${base}.js` : base;
  const flags = flagsOf(file);
  const cwd = path.dirname(file);
  const node = await run(process.execPath, [...flags, file], { env: own, cwd });
  const results = [];
  for (const mode of modes) {
    const mine = flags.filter((flag) => !FOREIGN.test(flag));
    const inMode = flagsOfMode(mode, name);
    const r = await run(ep9, ['run', ...inMode, ...mine, file],
      { env: { ...own, NAPI_GATE_FLAGS: inMode.join(' ') }, cwd });
    const same = r.status === node.status && (STATUS_ONLY.has(name) || r.stdout === node.stdout);
    results.push({ mode, ok: same, r });
  }
  return { name, node, results };
});

let bad = 0;
const count = Object.fromEntries(modes.map((mode) => [mode, 0]));
let valid = 0;
for (const { name, node, results } of rows) {
  if (node.status !== 0) {
    // (node itself fails in test_threads_report on some systems)
    if (known.has(name)) continue;
    console.log(`NODE   ${name}: node ends with ${node.status}\n${node.stderr.slice(0, 1500)}`);
    bad++;
    continue;
  }
  valid++;
  for (const { mode, ok, r } of results) {
    const reason = known.get(name);
    if (ok) {
      count[mode]++;
      if (reason !== undefined && o.strict) {
        console.log(`STALE  ${name} ${mode}: passes, but known-failures.txt has it`);
        bad++;
      }
      continue;
    }
    const text = (r.stderr.trim() || r.stdout.trim() || '(no output)').split('\n');
    const shown = o.verbose ? `\n    ${text.slice(0, 25).join('\n    ')}` : ` ${text[0].slice(0, 200)}`;
    if (reason === undefined) bad++;
    const why = reason === undefined ? 'FAIL  ' : `KNOWN `;
    console.log(`${why} ${name} ${mode}: status ${r.status};${reason === undefined ? shown : ` ${reason}`}`);
  }
}
for (const [name, reason] of known) {
  if (only.length === 0 && !reason.startsWith('not run: ') && !tests.includes(name)) {
    console.log(`STALE  ${name}: known-failures.txt has it, but there is no such test`);
    bad++;
  }
}
for (const mode of modes) console.log(`${mode}: ${count[mode]} of ${valid} tests give the result of node`);
process.exit(bad === 0 ? 0 : 1);
