// Where the time of a row goes: runs rows of a reading once more under perf (Linux only).
//
//   node tools/node-bench/profile.mjs --src <checkout that run.mjs used> --out <folder> --ep9 <ep9> --names <list.json> <rows.json>...
//
//   --names   the rows to look at (a JSON list of names; table.mjs --below writes one)
//   --part <i/n>, --engines t0,jitless,t1,sparkplug (default), --top <n> symbols (default 45)
//
// For each row and engine, two things, each only if the machine can do it:
//   perf record   the functions of the process with the most samples (<out>/<number>-<engine>.txt)
//   perf stat     instructions and cycles for one operation: a run with 2 n less a run with n, so the start is not in it
// The answers of all rows are in <out>/profile.json. The amount of work comes from the reading.
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { knobOf } from './configs.mjs';

const o = { part: '0/1', engines: 't0,jitless,t1,sparkplug', top: '45' };
const files = [];
for (let i = 2, a = process.argv; i < a.length; i++) if (a[i].startsWith('--')) o[a[i].slice(2)] = a[++i]; else files.push(a[i]);
if (!o.src || !o.out || !o.ep9 || !o.names || !files.length) { console.error('usage: the head of profile.mjs'); process.exit(2); }
const NODE = process.execPath;
o.ep9 = path.resolve(o.ep9);                  // the programs run in the checkout
const ENGINES = { t0: [o.ep9, 'run'], jitless: [NODE, '--jitless', '--perf-basic-prof'], t1: [o.ep9, 'run', '--tier=baseline'], sparkplug: [NODE, '--no-maglev', '--no-turbofan', '--perf-basic-prof'], node: [NODE] };
const src = path.resolve(o.src);
const LIST = path.join(path.dirname(fileURLToPath(import.meta.url)), 'list.cjs');
const listed = (file, env) => spawnSync(NODE, [LIST, path.join(src, 'benchmark/common.js'), path.join(src, 'benchmark', file)], { cwd: src, env: { ...process.env, ...env }, encoding: 'utf8' }).stdout ?? '';
const rows = new Map();
for (const f of files) for (const r of JSON.parse(readFileSync(f, 'utf8')).rows) if (r.work || !rows.has(r.name)) rows.set(r.name, r);
const [pi, pn] = o.part.split('/').map(Number);
const names = JSON.parse(readFileSync(o.names, 'utf8')).filter((_, i) => i % pn === pi);
mkdirSync(o.out, { recursive: true });
const have = (event) => spawnSync('perf', ['stat', '-x,', '-e', event, '--', 'true'], { encoding: 'utf8' }).stderr?.split('\n').some((l) => new RegExp(`^\\d+,.*${event.split(':')[0]}`).test(l)) ?? false;
const counters = have('instructions:u');
const out = [];
names.forEach((name, k) => {
  const row = rows.get(name);
  if (!row) { out.push({ name, why: 'not in the reading' }); return; }
  const knob = knobOf(row.file, row.conf);
  const id = String(k * pn + pi).padStart(3, '0');
  const res = { id, name, engines: {} };
  const setup = JSON.parse(/^NBLIST (.*)$/m.exec(listed(row.file, { NODE_TEST_DIR: os.tmpdir() }))?.[1] ?? '{}').setup;
  for (const e of o.engines.split(',')) {
    const work = row.work?.[e] ?? Object.entries(row.work ?? {}).find(([g]) => g.split('+').includes(e))?.[1];
    const conf = { ...row.conf };
    if (work) { const [key, v] = work.split('='); conf[key] = Number(v); }
    const linear = knob?.kind === 'linear' && conf[knob.key] > 1;
    const run = (pre, c) => {
      const dir = mkdtempSync(path.join(os.tmpdir(), 'nbp-'));
      const env = { ...process.env, NODE_RUN_BENCHMARK_FN: '', NODE_TEST_DIR: dir };
      delete env.NODE_OPTIONS;
      if (setup) listed(row.file, { NODE_TEST_DIR: dir, NB_SETUP: JSON.stringify([c]) });
      const r = spawnSync(pre[0], [...pre.slice(1), ...ENGINES[e], path.join(src, 'benchmark', row.file), ...Object.entries(c).map(([a, b]) => `${a}=${b}`)], { cwd: src, env, encoding: 'utf8', timeout: 180000, killSignal: 'SIGKILL', maxBuffer: 1 << 28 });
      rmSync(dir, { recursive: true, force: true });
      const m = /^NBENCH (.*)$/m.exec(r.stdout ?? '');
      return { ...(m ? JSON.parse(m[1]) : { why: r.error?.message ?? ((r.stderr ?? '').trim().slice(0, 300) || `exit ${r.status}`) }), err: r.stderr ?? '' };
    };
    const x = res.engines[e] = {};
    // Three times the work of the reading: the start of the process is then a small part of the samples.
    const c3 = linear ? { ...conf, [knob.key]: conf[knob.key] * 3 } : conf;
    const data = path.join(os.tmpdir(), `nbp-${process.pid}.data`);
    const rec = run(['perf', 'record', '-q', '-F', '1999', '-e', counters ? 'cycles:u' : 'cpu-clock', '-g', '-o', data, '--'], c3);
    if (rec.why) { x.why = rec.why; continue; }
    x.ms = rec.ns / 1e6;
    x.nsop = 1e9 / rec.rate;
    const rep = (...a) => (spawnSync('perf', ['report', '-i', data, '--stdio', '-q', '--no-inline', '--percent-limit', '0.4', ...a], { encoding: 'utf8', maxBuffer: 1 << 28 }).stdout ?? '').split('\n').filter((l) => l.trim());
    const flat = rep('--no-children', '-g', 'none', '--sort', 'dso,symbol');
    x.top = flat.slice(0, Number(o.top)).map((l) => l.trim().replace(/\s+/g, ' ').slice(0, 170));
    const callers = rep('--no-children', '-g', 'caller,0.5,callee,function,percent', '--max-stack', '12', '--sort', 'symbol').slice(0, 260);
    writeFileSync(path.join(o.out, `${id}-${e}.txt`), `${name}\n${e}: ${x.nsop.toFixed(1)} ns/op, timed part ${x.ms.toFixed(0)} ms\n\n${flat.slice(0, 80).join('\n')}\n\nCALLERS\n${callers.join('\n')}\n`);
    rmSync(data, { force: true });
    if (counters && linear) {
      const st = (c) => {
        const r = run(['perf', 'stat', '-x,', '-e', 'instructions:u,cycles:u,instructions:k,cycles:k', '--'], c);
        return Object.fromEntries([...r.err.matchAll(/^(\d+),[^,]*,((?:instructions|cycles):[uk])/gm)].map((m) => [m[2], Number(m[1])]));
      };
      const n = conf[knob.key];
      const one = st(conf);
      const two = st({ ...conf, [knob.key]: 2 * n });
      const ops = n * (rec.rate * rec.ns / 1e9) / c3[knob.key];           // operations as the program counts them
      x.stat = Object.fromEntries(Object.keys(one).map((ev) => [ev, Math.round((two[ev] - one[ev]) / ops * 10) / 10]));
    }
  }
  out.push(res);
  const f = (e) => (res.engines[e]?.nsop ? `${e} ${res.engines[e].nsop.toFixed(0)} ns${res.engines[e].stat ? ` ${res.engines[e].stat['instructions:u']} ins` : ''}` : `${e} ${res.engines[e]?.why ?? '-'}`);
  console.log(`${id} ${name.slice(0, 120)} | ${o.engines.split(',').map(f).join(' | ')}`);
  writeFileSync(path.join(o.out, 'profile.json'), JSON.stringify(out));
});
process.exit(out.some((r) => r.engines) ? 0 : 1);
