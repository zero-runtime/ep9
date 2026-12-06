// Driver: runs each config REPS times as a fresh process, reports median [min..max].
// usage: node drive.mjs <group> [reps]     groups: ctx global run module iso
import { spawnSync } from 'node:child_process';
import { appendFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
const here = dirname(fileURLToPath(import.meta.url));
const group = process.argv[2]; const REPS = +(process.argv[3] || 5);
const RT = {
  node: (s, a) => ['node', ['--expose-gc', '--experimental-shadow-realm', '--no-warnings', s, ...a]],
  nodevm: (s, a) => ['node', ['--expose-gc', '--experimental-vm-modules', '--no-warnings', s, ...a]],
  bun: (s, a) => ['bun', [s, ...a]],
  deno: (s, a) => ['deno', ['run', '-A', '--v8-flags=--expose-gc', s, ...a]],
};
const C = [];
const add = (rts, script, args, metrics) => { for (const rt of rts) C.push({ rt, script, args, metrics }); };
if (group === 'ctx') {
  for (const m of ['ctx', 'dont', 'ctx-run', 'dont-run']) add(['node', 'bun'], 'ctx.cjs', [m, '200'], ['usPerUnit', 'heapKBPerUnit', 'rssKBPerUnit']);
  for (const m of ['realm', 'realm-run']) add(['node', 'bun'], 'ctx.cjs', [m, '100'], ['usPerUnit', 'heapKBPerUnit', 'rssKBPerUnit']);
  for (const m of ['ctx', 'ctx-run']) add(['deno'], 'ctx.cjs', [m, '200'], ['usPerUnit', 'heapKBPerUnit', 'rssKBPerUnit']);
} else if (group === 'global') {
  for (const w of ['main', 'ctx', 'dont']) for (const k of ['rw', 'read', 'write', 'local'])
    add(w === 'dont' ? ['node', 'bun'] : ['node', 'bun', 'deno'], 'global.cjs', [w, k, w === 'ctx' ? '500000' : '5000000'], ['nsPerIter']);
} else if (group === 'run') {
  for (const m of ['main-reuse', 'script-reuse', 'dont-reuse', 'script-new', 'runInContext'])
    add(m === 'dont-reuse' ? ['node', 'bun'] : ['node', 'bun', 'deno'], 'run.cjs', [m, '20000'], ['usPerRun']);
  add(['node', 'bun', 'deno'], 'run.cjs', ['runInNewContext', '1000'], ['usPerRun']);
} else if (group === 'module') {
  for (const m of ['coldsrc', 'cold', 'samefile', 'reuse', 'cached'])
    add(['node', 'bun', 'deno'], 'module.cjs', [m, 'ctx', '20'], ['ctxMs', 'compileMs', 'runMs', 'totalMs']);
  add(['nodevm'], 'module.cjs', ['hdo', 'ctx', '20'], ['ctxMs', 'compileMs', 'runMs', 'totalMs']);
  add(['node', 'bun'], 'module.cjs', ['reuse', 'dont', '20'], ['ctxMs', 'compileMs', 'runMs', 'totalMs']);
  add(['node', 'bun'], 'module.cjs', ['coldsrc', 'dont', '20'], ['ctxMs', 'compileMs', 'runMs', 'totalMs']);
} else if (group === 'heap') {
  for (const m of ['reuse', 'coldsrc']) add(['node', 'bun', 'deno'], 'module.cjs', [m, 'ctx', '40', 'retain'], ['totalMs', 'heapKBPerCtx', 'rssKBPerCtx']);
} else if (group === 'iso') {
  for (const m of ['ctx', 'worker', 'spawn']) add(['node', 'bun', 'deno'], 'iso.cjs', [m, '20'], ['msMedian']);
} else throw new Error('bad group');
const med = a => { const s = [...a].sort((x, y) => x - y); const n = s.length; return n % 2 ? s[(n - 1) / 2] : (s[n / 2 - 1] + s[n / 2]) / 2; };
const t0 = Date.now();
for (const c of C) {
  const vals = {}; let last;
  for (let r = 0; r < REPS; r++) {
    const [cmd, args] = RT[c.rt](join(here, c.script), c.args);
    const p = spawnSync(cmd, args, { cwd: here, encoding: 'utf8', timeout: 60000 });
    const line = (p.stdout || '').trim().split('\n').filter(l => l.startsWith('{')).pop();
    if (!line) { console.log(`FAIL ${c.rt} ${c.script} ${c.args.join(' ')}: ${(p.stderr || '').replace(/\x1b\[[0-9;]*m/g, '').slice(0, 300)}`); break; }
    last = JSON.parse(line);
    appendFileSync(join(here, 'results/raw.jsonl'), JSON.stringify({ group, cfg: c.rt, args: c.args, ...last }) + '\n');
    for (const m of c.metrics) (vals[m] ||= []).push(last[m]);
  }
  if (!last) continue;
  const cols = c.metrics.map(m => `${m}=${+med(vals[m]).toFixed(3)} [${Math.min(...vals[m])}..${Math.max(...vals[m])}]`).join('  ');
  const s = `${group}\t${c.rt}(${last.rt})\t${c.script} ${c.args.join(' ')}\t${cols}`;
  console.log(s); appendFileSync(join(here, 'results/summary.tsv'), s + '\n');
}
console.log(`# ${group}: ${C.length} configs x ${REPS} reps in ${((Date.now() - t0) / 1000).toFixed(1)} s`);
