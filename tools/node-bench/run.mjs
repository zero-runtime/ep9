// Runs node's own benchmark programs (benchmark/ of a node checkout) in several engines on one machine and writes one row
// for each configuration: the rate of each engine, the ratios of the pairs, and a word that says if the ratio means something.
//
//   node tools/node-bench/run.mjs --src <node checkout> --out <rows.json> --ep9 <ep9> [options] -- [module | module/file.js]...
//
//   --ep9 <path>            the 5 usual engines: t0 = ep9 run, jitless = node --jitless, t1 = ep9 run --tier=baseline,
//                           sparkplug = node --no-maglev --no-turbofan, node = node; node = the program that runs this file
//   --engine <name=command> another engine (more than one allowed; then --ep9 is not needed)
//   --pair <a/b>            a ratio to compute (default t0/jitless, t1/sparkplug, t1/node)
//   --maxconf <n>           configurations for each file, a spread over its list (default 6)
//   --rounds <n>            rounds at least (default 3); --maxrounds <n> rounds at most for a pair that is not clear (default 9)
//   --target <ms>           the length of the timed part in the slower engine of a pair (default 300; plain node gets 3 times that)
//   --part <i/n>            only the rows of this machine
//   --rows <file>           only the rows that this file names (a JSON list, or the rows.json of another run); the name of a
//                           program alone = all its configurations;
//                           a name that no program has goes to the list of what is left out
//   --limit <ms>            one process (default 60000); --minutes <n> the whole run (rows after that say "no time")
//   --list                  prints the rows and measures nothing
//
// No name after `--` = all modules of configs.mjs. Exit code: 0 = rows were measured, 1 = none, 2 = wrong arguments.
import { spawn, spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, openSync, closeSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { median, medianRanks, sorted } from '../bench/lib/stats.mjs';
import { CAP, LEAST, LEFT_OUT, MODULES, NOT_MEASURED, OPENS, knobOf, rowName as nameOf, spread } from './configs.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const die = (m) => { console.error(`node-bench: ${m}`); process.exit(2); };

const opt = { engine: [], pair: [], maxconf: 6, rounds: 3, maxrounds: 9, target: 300, part: '0/1', limit: 60000, minutes: 0 };
const want = [];
{
  const a = process.argv.slice(2);
  for (let i = 0; i < a.length; i++) {
    if (a[i] === '--') { want.push(...a.slice(i + 1)); break; }
    const k = a[i].replace(/^--/, '');
    if (k === 'list') { opt.list = true; continue; }
    if (!a[i].startsWith('--') || a[i + 1] === undefined) die(`wrong argument ${a[i]}`);
    const v = a[++i];
    if (Array.isArray(opt[k])) opt[k].push(v); else opt[k] = typeof opt[k] === 'number' ? Number(v) : v;
  }
}
if (!opt.src || (!opt.out && !opt.list)) die('--src and --out are needed (the head of run.mjs says how)');
const BENCH = path.resolve(opt.src, 'benchmark');
const COMMON = path.join(BENCH, 'common.js');
if (!existsSync(COMMON)) die(`no benchmark/common.js in ${opt.src}`);
// Some programs have the folder of the checkout in an argument: the name of a row must be the same on each machine.
const ROOTS = [path.dirname(BENCH), realpathSync(path.dirname(BENCH))].flatMap((r) => [r, r.replaceAll('/', '\\')]).sort((a, b) => b.length - a.length);
const rowName = (file, conf) => ROOTS.reduce((s, r) => s.replaceAll(r, '<node>'), nameOf(file, conf));
const NODE = process.execPath;
if (opt.ep9) {
  opt.ep9 = path.resolve(opt.ep9);              // the programs run in the checkout
  opt.engine.push(`t0=${opt.ep9} run`, `jitless=${NODE} --jitless`, `t1=${opt.ep9} run --tier=baseline`,
                  `sparkplug=${NODE} --no-maglev --no-turbofan`, `node=${NODE}`);
}
const tmpRoot = mkdtempSync(path.join(os.tmpdir(), 'node-bench-'));
process.on('exit', () => rmSync(tmpRoot, { recursive: true, force: true }));
const engines = opt.engine.map((e) => {
  const i = e.indexOf('=');
  if (i < 1) die(`--engine ${e}: name=command`);
  const cmd = e.slice(i + 1).split(' ');
  // What process.execPath is in this engine: a child that a program starts then runs the same engine with the same flags.
  const exe = path.join(tmpRoot, e.slice(0, i));
  writeFileSync(exe, `#!/bin/sh\nexec ${cmd.map((w) => `'${w}'`).join(' ')} "$@"\n`);
  chmodSync(exe, 0o755);
  return { name: e.slice(0, i), cmd, exe };
});
if (!engines.length && !opt.list) die('no engine: give --ep9 or --engine');
const byName = new Map(engines.map((e) => [e.name, e]));
const pairs = (opt.pair.length ? opt.pair : ['t0/jitless', 't1/sparkplug', 't1/node']).map((p) => p.split('/'))
  .filter(([a, b]) => byName.has(a) && byName.has(b));
if (!pairs.length && !opt.list) die('no pair of engines');
// Engines that share a pair get the same amount of work; t0/jitless and t1/sparkplug/node are two groups.
const groups = [];
for (const p of pairs) {
  const g = groups.find((x) => p.some((n) => x.includes(n)));
  if (g) g.push(...p.filter((n) => !g.includes(n))); else groups.push([...p]);
}

// The harness in the checkout (a second run finds it there).
const NODE_COMMON = path.join(BENCH, 'common.node.js');
if (!existsSync(NODE_COMMON)) renameSync(COMMON, NODE_COMMON);
copyFileSync(path.join(HERE, 'harness.cjs'), COMMON);

const cleanEnv = { ...process.env, NO_COLOR: '1' };
for (const k of ['NODE_OPTIONS', 'NODE_BENCHMARK_FLAGS', 'NODE_RUN_BENCHMARK_GROUPS', 'NODE_TEST_CONTEXT', 'FORCE_COLOR']) delete cleanEnv[k];
const args = (conf) => Object.entries(conf).map(([k, v]) => `${k}=${v}`);

function errorOf(text) {
  const lines = text.split('\n').map((l) => l.trim()).filter((l) => l && !/^(at |\^|Node\.js v)/.test(l));
  const l = lines.find((x) => /\b\w*(Error|Exception)( \[\w+\])?:|panicked/.test(x)) ?? lines.at(-1) ?? '';
  // ep9 puts the place in front of the message, node puts it on a line of its own.
  return l.replace(/^\S+:\d+:\d+: /, '').slice(0, 240);
}

// One process. The output goes to a file, so a child of the program that stays (yes, a worker) holds nothing up.
function run(engine, file, conf, dir, flags = []) {
  return new Promise((done) => {
    const log = path.join(tmpRoot, 'out.txt');
    const fd = openSync(log, 'w');
    const child = spawn(engine.cmd[0], [...engine.cmd.slice(1), ...flags, path.join(BENCH, file), ...args(conf)], {
      cwd: path.resolve(opt.src), detached: true, stdio: ['ignore', fd, fd],
      env: { ...cleanEnv, NODE_RUN_BENCHMARK_FN: '', NODE_TEST_DIR: dir, NB_EXEC: engine.exe },
    });
    closeSync(fd);
    let late = false;
    const kill = () => { try { process.kill(-child.pid, 'SIGKILL'); } catch { /* all are gone */ } };
    const timer = setTimeout(() => { late = true; kill(); }, opt.limit);
    const fin = (code, sig, error) => {
      clearTimeout(timer);
      if (child.pid) kill();
      const text = readFileSync(log, 'utf8');
      const m = /^NBENCH (.*)$/m.exec(text);
      const r = m && JSON.parse(m[1]);
      if (r && code === 0 && r.rate > 0) return done({ rate: r.rate, ms: r.ns / 1e6, cpu: r.cpu / 1e6 });
      const rest = text.replace(/^NBENCH .*$/m, '');
      done({ why: late ? `TIMEOUT after ${opt.limit / 1000} s` : error?.message ?? (errorOf(rest) || (code === 0 ? 'it ended with no result' : `exit ${code ?? sig}`)) });
    };
    child.on('error', (e) => fin(-1, null, e));
    child.on('exit', (code, sig) => fin(code, sig));
  });
}

function list(file) {
  const env = { ...cleanEnv };
  const r = spawnSync(NODE, [path.join(HERE, 'list.cjs'), COMMON, path.join(BENCH, file)], { cwd: path.resolve(opt.src), env: { ...env, NODE_TEST_DIR: tmpRoot }, encoding: 'utf8', timeout: 60000 });
  const m = /^NBLIST (.*)$/m.exec(r.stdout ?? '');
  return m ? JSON.parse(m[1]) : { why: errorOf(r.stderr ?? '') || 'node cannot load it' };
}

function setup(file, confs, dir) {
  const r = spawnSync(NODE, [path.join(HERE, 'list.cjs'), COMMON, path.join(BENCH, file)], { cwd: path.resolve(opt.src), env: { ...cleanEnv, NODE_TEST_DIR: dir, NB_SETUP: JSON.stringify(confs) }, encoding: 'utf8', timeout: 300000 });
  return /^NBSETUP ok$/m.test(r.stdout ?? '') ? '' : errorOf(r.stderr ?? '') || 'setup failed';
}

// Round numbers: some programs halve n, or count with n % 4, and end only if it comes out even.
function round(n) {
  if (n >= 1000) { const p = Math.max(100, 10 ** (Math.floor(Math.log10(n)) - 2)); return Math.round(n / p) * p; }
  return n >= 12 ? Math.round(n / 12) * 12 : Math.max(1, Math.round(n));
}

// The most that the runner multiplies node's own amount of work with (es/string-repeat.js does 0.2 ms with its own).
const MOST = 2000;

/** What the runner can do with the amount of work of a program; null = it is fixed. */
function knobFor(file, conf) {
  const knob = knobOf(file, conf);
  if (!knob || knob.kind === 'seconds' || (knob.kind === 'linear' && conf[knob.key] === 1)) return null;
  const pow2 = knob.kind === 'pow2';
  const v0 = conf[knob.key];
  // A setup makes the files for node's own amount, so more is not possible there.
  const top = pow2 ? 14 : v0 * (info.get(file).setup || CAP[file] ? 1 : MOST);
  const least = pow2 ? 0 : Math.min(v0, LEAST[file] ?? 1);
  const units = (v) => (pow2 ? 2 ** v : v);
  const value = (u) => Math.min(top, Math.max(least, pow2 ? Math.round(Math.log2(u)) : round(u)));
  const more = (v, times) => { const next = value(units(v) * times); return next > v ? next : Math.min(top, v + 1); };
  return { key: knob.key, first: pow2 ? v0 : Math.max(least, round(v0 / 1000)), v0, top, units, value, more };
}

// The amount of work of a group: the slower engine needs about --target ms. Every engine of the group gets the same. An engine
// that fails is in `why`, and the amount that it failed with is in `at`.
async function work(file, conf, names, dir, why, at) {
  const k = knobFor(file, conf);
  if (!k) {
    const fixed = knobOf(file, conf);
    return { knob: null, conf: fixed?.kind === 'seconds' ? { ...conf, [fixed.key]: Math.min(conf[fixed.key], Math.max(1, opt.target / 1000)) } : conf };
  }
  let v = k.first;
  let slow = 0;
  for (const name of names) {
    if (why[name]) continue;
    for (let i = 0; i < 10; i++) {
      const r = await run(byName.get(name), file, { ...conf, [k.key]: v }, dir);
      if (r.why) { why[name] = r.why; at[name] = v; break; }
      if (r.ms >= opt.target / 4 || v >= k.top) { slow = Math.max(slow, r.ms / k.units(v)); break; }
      v = k.more(v, Math.min(40, Math.max(2, opt.target / 2 / Math.max(r.ms, 0.01))));
    }
    // The next engine starts where the work of the slowest one so far is.
    if (slow) v = k.value(opt.target / 2 / slow);
  }
  return { knob: k, conf: { ...conf, [k.key]: slow ? k.value(opt.target / slow) : k.v0 } };
}

/** The word of a pair: its paired ratios, one for each round. */
function judge(ratios, msA, msB) {
  const s = sorted(ratios);
  const m = median(s);
  const ranks = medianRanks(s.length);
  const [lo, hi] = ranks ? [s[ranks[0] - 1], s[ranks[1] - 1]] : [s[0], s.at(-1)];
  return { ratio: m, lo, hi, n: s.length, word: lo >= 1 ? 'ok' : hi < 1 ? 'below' : 'unclear', short: Math.min(msA, msB) < 20 };
}

// Plain node is far faster than the others of its group, and its compilers need some 100 ms before they are done. So it gets an
// amount of work of its own, this many times --target, or its part of the row is mostly its warm-up.
const NODE_TIMES = 3;

async function measure(file, conf0, dir) {
  const row = { name: rowName(file, conf0), file, conf: conf0, why: {}, engines: {}, pairs: {} };
  for (const g of groups) {
    const live = () => g.filter((n) => !row.why[n]);
    const mine = pairs.filter(([a]) => g.includes(a));
    const at = {};
    let w = await work(file, conf0, g, dir, row.why, at);
    // An engine can fail only because of the amount of work that the runner chose (open files, the size of an array, the time
    // limit). So node's own amount decides: if the engine runs with it, the whole group does, and the failure is no failure
    // (the row keeps it as `back`). A failure with node's own amount stays: a second try that passes does not take it away.
    const real = new Set();                     // engines that fail with node's own amount too
    const back = async () => {
      if (!w.knob) return false;
      for (const x of g) if (at[x] === conf0[w.knob.key]) real.add(x);
      for (const n of g.filter((x) => row.why[x] && !real.has(x))) {
        if ((await run(byName.get(n), file, conf0, dir)).why) { real.add(n); continue; }
        for (const x of g.filter((y) => row.why[y] && !real.has(y))) {
          row.back = { ...row.back, [x]: `${w.knob.key}=${at[x]}: ${row.why[x]}` };
          delete row.why[x];
        }
        w = { knob: null, conf: conf0 };
        return true;
      }
      return false;
    };
    let got;
    let own;                                    // the work of plain node, if it has its own
    const ratios = ([a, b]) => got[a].map((x, i) => x.rate / got[b][i].rate);
    const ms = (n) => median(got[n].map((x) => x.ms));
    const once = async (n) => {
      let x = await run(byName.get(n), file, (n === 'node' && own) || w.conf, dir);
      if (n !== 'node' || own || !w.knob) return x;
      let c = w.conf;
      for (let i = 0; i < 5 && !x.why && x.ms < opt.target * NODE_TIMES / 2 && c[w.knob.key] < w.knob.top; i++) {
        c = { ...c, [w.knob.key]: w.knob.more(c[w.knob.key], Math.min(100, opt.target * NODE_TIMES / Math.max(x.ms, 0.1))) };
        const y = await run(byName.get(n), file, c, dir);
        if (y.why) break;                       // too much work for this program: the last good amount stays
        x = y;
        own = c;
      }
      return x;
    };
    const rounds = async () => {
      let again = 2;
      own = null;
      got = Object.fromEntries(g.map((n) => [n, []]));
      for (let r = 0; r < opt.maxrounds && live().length > 1; r++) {
        for (const n of r % 2 ? live().reverse() : live()) {
          const x = await once(n);
          if (x.why) { row.why[n] = x.why; at[n] = ((n === 'node' && own) || w.conf)[w.knob?.key]; } else got[n].push(x);
        }
        const ns = live();
        if (ns.length < 2) break;
        // The short runs before said too little about the speed: once or twice more work, and the rounds start again.
        const longest = Math.max(...ns.filter((n) => n !== 'node' || !own).map((n) => got[n][0].ms));
        if (r === 0 && w.knob && again > 0 && longest < opt.target / 2 && w.conf[w.knob.key] < w.knob.top) {
          w.conf = { ...w.conf, [w.knob.key]: w.knob.more(w.conf[w.knob.key], Math.min(40, opt.target / longest)) };
          own = null;
          got = Object.fromEntries(g.map((n) => [n, []]));
          again--; r = -1; continue;
        }
        if (r + 1 < opt.rounds) continue;
        const open = mine.filter(([a, b]) => a !== 't1' || b !== 'node').filter(([a, b]) => !row.why[a] && !row.why[b])
          .some((p) => { const j = judge(ratios(p), ms(p[0]), ms(p[1])); return j.word !== 'ok' || j.short; });
        if (!open) break;
      }
    };
    await rounds();
    if (await back()) await rounds();
    for (const n of live()) {
      if (!got[n].length) continue;
      row.engines[n] = { rate: median(got[n].map((x) => x.rate)), ms: ms(n), cpu: median(got[n].map((x) => x.cpu)), nsop: median(got[n].map((x) => 1e6 * x.ms / (x.rate * x.ms / 1000))), cpuop: median(got[n].map((x) => 1e6 * x.cpu / (x.rate * x.ms / 1000))) };
    }
    for (const p of mine) {
      if (row.why[p[0]] || row.why[p[1]] || !got[p[0]].length) continue;
      const r = ratios(p);
      row.pairs[p.join('/')] = { ...judge(r, ms(p[0]), ms(p[1])), rounds: r, cpu: row.engines[p[1]].cpuop / row.engines[p[0]].cpuop };
    }
    const knob = knobOf(file, conf0);
    if (knob) row.work = { ...row.work, [g.join('+')]: `${knob.key}=${w.conf[knob.key]}`, ...(own ? { node: `${knob.key}=${own[knob.key]}` } : {}) };
  }
  return row;
}

// 1. The rows.
const info = new Map();
const plan = [];
const left = [];
const only = opt.rows && new Set((() => { const j = JSON.parse(readFileSync(opt.rows, 'utf8')); return (Array.isArray(j) ? j : j.rows).map((r) => (typeof r === 'string' ? r : r.name)); })());
const names = want.length ? want : MODULES;
for (const w of names) {
  if (!w.endsWith('.js') && !existsSync(path.join(BENCH, w))) die(`no benchmark/${w}`);
  const files = w.endsWith('.js') ? [w] : readdirSync(path.join(BENCH, w)).filter((f) => f.endsWith('.js')).sort().map((f) => `${w}/${f}`);
  for (const file of files) {
    if (only && ![...only].some((n) => n.startsWith(file))) continue;
    if (LEFT_OUT[file]) { left.push({ file, why: LEFT_OUT[file] }); continue; }
    const l = list(file);
    if (l.why) { left.push({ file, why: `node cannot list it: ${l.why}` }); continue; }
    if (!l.queue.length) { left.push({ file, why: `node's own filter keeps none of its ${l.all} configurations` }); continue; }
    info.set(file, l);
    if (l.flags.some((f) => !OPENS.has(f))) { left.push({ file, why: `its flags are a part of what it measures: ${l.flags.join(' ')}` }); continue; }
    const s = spread(file, l.queue, only ? Infinity : opt.maxconf);
    const mine = only ? s.picked.filter((c) => only.has(file) || only.has(rowName(file, c))) : s.picked;
    for (const conf of mine) plan.push({ file, conf, of: s.all, picked: s.picked.length });
  }
}
for (const n of only ?? []) {
  if (!plan.some((p) => p.file === n || rowName(p.file, p.conf) === n) && !left.some((l) => n.startsWith(l.file))) left.push({ file: n, why: 'named in --rows, and no program has it' });
}
const [pi, pn] = opt.part.split('/').map(Number);
if (!(pi < pn)) die(`--part ${opt.part}`);
const mine = [];
for (const p of plan.filter((_, i) => i % pn === pi)) {
  // Many files name a flag that the program does not need, or that only some configurations need. So each configuration is
  // asked: it needs the flag if plain node fails without it. Only this machine's part, so that all machines share one plan.
  const { flags } = info.get(p.file);
  if (flags.length) {
    const conf = { ...p.conf };
    const knob = knobOf(p.file, conf);
    if (knob?.kind === 'linear') conf[knob.key] = Math.min(conf[knob.key], 10);
    const dir = mkdtempSync(path.join(tmpRoot, 'probe-'));
    const r = await run({ cmd: [NODE], exe: NODE }, p.file, conf, dir);
    rmSync(dir, { recursive: true, force: true });
    if (r.why) { left.push({ file: p.file, name: rowName(p.file, p.conf), why: `needs ${flags.join(' ')} (${r.why.slice(0, 100)})` }); continue; }
  }
  mine.push(p);
}
if (opt.list) {
  for (const p of mine) console.log(`${rowName(p.file, p.conf)} (${p.picked} of ${p.of})`);
  for (const l of left) console.log(`LEFT OUT ${l.name ?? l.file}: ${l.why}`);
  process.exit(mine.length ? 0 : 1);
}

// 2. The runs.
// Linux on arm64 has no model in /proc/cpuinfo; lscpu knows the core.
let cpu = os.cpus()[0]?.model ?? '';
if (!cpu || cpu === 'unknown') cpu = /^Model name:\s*(.*)$/m.exec(spawnSync('lscpu', [], { encoding: 'utf8' }).stdout ?? '')?.[1] ?? 'not named';
const meta = { form: 1, tool: 'tools/node-bench/run.mjs', target: `${process.platform}-${process.arch}`, cpu, cores: os.cpus().length, node: process.version,
               date: new Date().toISOString(), commit: opt.commit ?? null, part: opt.part, maxconf: opt.maxconf, rounds: opt.rounds, target_ms: opt.target,
               engines: engines.map((e) => ({ name: e.name, flags: e.cmd.slice(1).join(' ') })) };
const rows = [];
const files = {};
for (const p of plan) files[p.file] = { picked: p.picked, of: p.of };
// The file is whole at each moment (a new one takes the place of the old one) and says which rows must be in it, so that the
// table finds the rows of a machine that stopped.
const expected = mine.map((p) => rowName(p.file, p.conf));
const save = () => {
  mkdirSync(path.dirname(path.resolve(opt.out)), { recursive: true });
  writeFileSync(`${opt.out}.part`, JSON.stringify({ ...meta, files, left, not_measured: want.length ? {} : NOT_MEASURED, expected, rows }));
  renameSync(`${opt.out}.part`, opt.out);
};
save();
const began = Date.now();
const fmt = (row) => pairs.map(([a, b]) => {
  const p = row.pairs[`${a}/${b}`];
  if (p) return `${a}/${b} ${p.ratio.toFixed(2)}${p.word === 'unclear' ? '?' : ''}${p.short ? ' short' : ''} (${p.lo.toFixed(2)}-${p.hi.toFixed(2)}, cpu ${p.cpu.toFixed(2)})`;
  return `${a}/${b} ${row.why[a] ? 'FAIL' : 'no reference'}`;
}).join(' | ');
for (const p of mine) {
  if (opt.minutes && Date.now() - began > opt.minutes * 60000) { rows.push({ name: rowName(p.file, p.conf), file: p.file, conf: p.conf, why: { all: 'no time' }, engines: {}, pairs: {} }); continue; }
  const dir = mkdtempSync(path.join(tmpRoot, 't-'));
  const bad = info.get(p.file).setup ? setup(p.file, info.get(p.file).queue, dir) : '';
  const row = bad ? { name: rowName(p.file, p.conf), file: p.file, conf: p.conf, why: { all: `setup: ${bad}` }, engines: {}, pairs: {} } : await measure(p.file, p.conf, dir);
  rmSync(dir, { recursive: true, force: true });
  rows.push(row);
  const err = Object.entries(row.why).map(([k, v]) => `${k}: ${v}`)[0];
  console.log(`${row.name.slice(0, 150)} | ${fmt(row)}${err ? ` | ${err.slice(0, 160)}` : ''}`);
  save();
}
save();
const done = rows.filter((r) => Object.keys(r.pairs).length);
for (const [a, b] of pairs) {
  const v = done.map((r) => r.pairs[`${a}/${b}`]).filter(Boolean);
  if (v.length) console.log(`SUMMARY ${a}/${b}: geomean ${Math.exp(v.reduce((s, x) => s + Math.log(x.ratio), 0) / v.length).toFixed(3)}, ${v.filter((x) => x.ratio >= 1).length} of ${v.length} rows at or above 1.00, lowest ${Math.min(...v.map((x) => x.ratio)).toFixed(2)}`);
}
console.log(`SUMMARY rows ${rows.length}, measured ${done.length}, with a failure ${rows.filter((r) => Object.keys(r.why).length).length}, left out ${left.length}`);
process.exit(done.length ? 0 : 1);
