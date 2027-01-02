// The gate of ahead-of-time code: does it build, does it run, is the result that of node 24.22.1, did native
// code run, and how fast is it.
//
//   programs ─► node --import record.mjs ─► the files that each one loads
//            ─► for each mode: [a training run ─► facts] ─► ep9c build ─► units + units.json
//            ─► one run with the counters on: units used? compiles 0? native code entered?
//            ─► --runs measured runs, the modes in turn ─► compare each output with node, byte by byte
//            ─► PASS, or what is wrong, for each program and mode ─► JSON and a table
//
// usage: node tools/aot-gate/run.mjs --ep9 <ep9> --ep9c <ep9c> [options]
//   --ep9 <path>         the ep9 that is tested (its command is `ep9 run`)
//   --ep9c <path>        the ep9c of the same commit. Without it each mode with units is "not built"
//   --jitless <path>     the ep9 built with no JIT (cargo build -p ep9_cli --no-default-features)
//   --programs <list>    names or groups of programs.mjs (default: start,typed,lies,apps; short; all: tools too)
//   --modes <list>       names of modes.mjs (default: all)
//   --must <list>        modes that have to be built: "not built" is a failure of the gate
//   --runs <n>           measured runs of each program in each mode, one at a time (default 0: no speed, and the
//                        check runs on all cores)
//   --rounds <n>         rounds of a typed program (default 1; as the files are: 5)
//   --strip              the TypeScript programs without their types (as node takes them away)
//   --perf               the share of time in native code, by perf (Linux)
//   --extra <name=cmd>   one more engine for the speed table; {file}, {name} and {args} in the command
//   --strict             a known failure that is gone is an error too (else it is only said)
//   --known <file>       the known failures (default known.txt beside this file; none: no list)
//   --work <dir>         a folder that this script makes and empties (default target/aot-gate)
//   --out <file> --table <file>   the report as JSON, and as Markdown
//   --seconds <n>        the limit of one run (default 120)
//   --jobs <n>           how many programs run at the same time in the check (default: the cores)
// The node that runs this script is the reference: it must be 24.22.1.
// Status: 0 = no failure but the known ones; 1 = a failure; 2 = usage.
// Network: none.
import { spawn, spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { stripTypeScriptTypes } from 'node:module';
import { availableParallelism, cpus, loadavg } from 'node:os';
import { basename, dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { MODES } from './modes.mjs';
import { select } from './programs.mjs';
import { tableOf } from './table.mjs';
import { TOOLS } from './tools.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '../..');
const NODE = 'v24.22.1';

function stop(message) {
  console.error(`aot-gate: ${message}`);
  process.exit(2);
}

// ---- the options ----

const str = (value) => ({ type: 'string', default: value });
let opt;
try {
  opt = parseArgs({
    options: {
      ep9: { type: 'string' }, ep9c: { type: 'string' }, jitless: { type: 'string' }, out: { type: 'string' },
      table: { type: 'string' }, programs: str('start,typed,lies,apps'), modes: str(Object.keys(MODES).join()), must: str(''),
      runs: str('0'), rounds: str('1'), jobs: str(`${availableParallelism()}`), work: str(join(root, 'target', 'aot-gate')), seconds: str('120'), known: str(join(here, 'known.txt')),
      extra: { type: 'string', multiple: true, default: [] }, strip: { type: 'boolean', default: false },
      perf: { type: 'boolean', default: false }, strict: { type: 'boolean', default: false },
    },
  }).values;
  opt.programs = select(opt.programs);
} catch (e) {
  stop(e.message);
}
const list = (text) => text.split(',').filter(Boolean);
const modes = list(opt.modes);
if (!modes.includes('node')) modes.unshift('node');
for (const m of [...modes, ...list(opt.must)]) if (!Object.hasOwn(MODES, m)) stop(`no mode ${m}`);
if (!opt.ep9) stop('--ep9 <path> is missing');
if (process.version !== NODE) stop(`node is ${process.version}, the reference is ${NODE}`);
for (const key of ['ep9', 'ep9c', 'jitless']) {
  if (opt[key] === undefined) continue;
  opt[key] = resolve(opt[key]);
  if (!existsSync(opt[key])) stop(`there is no ${opt[key]}`);
}
const runs = Number(opt.runs);
const limit = Number(opt.seconds) * 1000;
let work = resolve(opt.work);
const mark = join(work, '.aot-gate');
if (existsSync(work) && !existsSync(mark)) stop(`${work} is there and not made by this script`);
rmSync(work, { recursive: true, force: true });
mkdirSync(work, { recursive: true });
writeFileSync(mark, '');
work = realpathSync(work); // The names of the loaded files have no link in them.

const env = { ...process.env, EP9_CODE_CACHE: 'off', NO_COLOR: '1' };
for (const key of ['CI', 'NODE_OPTIONS', 'NODE_ENV', 'FORCE_COLOR', 'GITHUB_ACTIONS', 'PORT']) delete env[key];

// A tool of the self test is a script.
const tool = (path) => (path.endsWith('.mjs') ? [process.execPath, path] : [path]);
const help = (path, ...args) => {
  if (!path) return '';
  const [cmd, ...first] = tool(path);
  const r = spawnSync(cmd, [...first, ...args], { encoding: 'utf8', env });
  return `${r.stdout}\n${r.stderr}`;
};
const HELP = { ep9: help(opt.ep9, 'run', '--help'), ep9c: help(opt.ep9c, '--help') };

// Why the mode `name` cannot run; empty when it can.
function notBuilt(name) {
  const m = MODES[name];
  if (m.units && !opt.ep9c) return 'no --ep9c';
  if (m.engine === 'jitless' && !jitless()) return 'no --jitless';
  const missing = (m.needs ?? []).filter(([tool, flag]) => !flag.test(HELP[tool]));
  return missing.map(([tool, flag]) => `${tool} has no ${String(flag).replace(/^\/|\/m?$|\\b|\^| \*|\(usage: \)\?/g, '')}`).join(', ');
}

// The command of an ep9 with no JIT in the process.
function jitless() {
  if (/--jitless/.test(HELP.ep9)) return [...tool(opt.ep9), 'run', '--jitless'];
  return opt.jitless && [...tool(opt.jitless), 'run'];
}

const command = (m) => ({ node: [process.execPath, '--no-warnings'], ep9: [...tool(opt.ep9), 'run'], jitless: jitless() })[m.engine];

// ---- the programs ----

// The programs are copied, so a unit folder, a stripped file or an output never comes into the repository.
cpSync(join(here, 'programs'), join(work, 'src', 'programs'), { recursive: true });
for (const f of readdirSync(join(work, 'src', 'programs', 'typed'))) {
  const file = join(work, 'src', 'programs', 'typed', f);
  writeFileSync(file, readFileSync(file, 'utf8').replace(/^const ROUNDS = \d+;/m, `const ROUNDS = ${Number(opt.rounds)};`));
}
const plainText = opt.strip || modes.some((m) => MODES[m].plain);
for (const f of plainText ? readdirSync(join(work, 'src'), { recursive: true }) : []) {
  if (!f.endsWith('.ts')) continue;
  const text = readFileSync(join(work, 'src', f), 'utf8');
  // The same lines and columns. The imports name .ts files: those stay, and their text has no types.
  const plain = stripTypeScriptTypes(text);
  mkdirSync(dirname(join(work, 'plain', f)), { recursive: true });
  writeFileSync(join(work, 'plain', f), plain);
  if (opt.strip) writeFileSync(join(work, 'src', f), plain);
}
const programs = opt.programs.map((p) => ({ args: [], status: 0, ...p }));
for (const p of programs) if (p.tool) Object.assign(p, TOOLS[p.tool]({ root, work, name: p.name, stop }));
const fileOf = (p, plain) => {
  const file = join(work, 'src', p.file);
  if (!plain || !p.file.endsWith('.ts')) return file;
  // For `node --jitless`: node takes the types away with WebAssembly, which that mode does not have.
  const to = join(work, 'src', dirname(p.file), '..', '.plain', basename(dirname(p.file)));
  if (!existsSync(to)) {
    cpSync(join(work, 'plain', dirname(p.file)), to, { recursive: true });
    for (const f of readdirSync(to)) {
      if (!f.endsWith('.ts')) continue;
      writeFileSync(join(to, f.replace(/ts$/, 'js')), readFileSync(join(to, f), 'utf8').replace(/(from '\.[^']*\.)ts'/g, "$1js'"));
      rmSync(join(to, f));
    }
  }
  return join(to, basename(p.file).replace(/ts$/, 'js'));
};

// ---- one run ----

// A process: { status, stdout, stderr, wall }. `status` is the exit status, a signal, or `timeout`.
const spawned = (cmd, args, cwd, more = {}) => new Promise((done) => {
  const at = process.hrtime.bigint();
  const child = spawn(cmd, args, { cwd, env: { ...env, ...more }, stdio: ['ignore', 'pipe', 'pipe'] });
  const text = { stdout: '', stderr: '' };
  let late = false;
  for (const s of ['stdout', 'stderr']) child[s].setEncoding('utf8').on('data', (d) => { text[s] += d; });
  const guard = setTimeout(() => {
    late = true;
    child.kill('SIGKILL');
  }, limit);
  child.on('error', (e) => { text.stderr += e.message; });
  child.on('close', (status, signal) => {
    clearTimeout(guard);
    done({ ...text, status: late ? 'timeout' : (status ?? signal), wall: Number(process.hrtime.bigint() - at) / 1e6 });
  });
});

// The rounds of an output and the lines that are left.
function timesOf(p, text) {
  const [rounds, lines] = [[], []];
  for (const line of text.split('\n')) {
    const [word, , ms] = line.split(' ');
    if (p.rounds && word === 'time') rounds.push(Number(ms));
    else if (p.rounds && word === 'WARM') rounds.push(...line.split(' ').slice(1).map(Number));
    else if (!p.rounds || word !== 'part') lines.push(line);
  }
  return { rounds, stdout: p.stdout ? p.stdout(lines.join('\n')) : lines.join('\n') };
}

// Runs `p` with the command `cmd` (the words before the file). `name`: the folder of its output files.
async function run(p, name, cmd, { plain = false, more = {} } = {}) {
  const out = join(work, 'out', name, p.name);
  if (p.files) {
    rmSync(out, { recursive: true, force: true });
    mkdirSync(out, { recursive: true });
    p.before?.(out);
  }
  const args = [...cmd.slice(1), fileOf(p, plain), ...(p.files ? p.commandLine(out) : p.args)];
  const r = await spawned(cmd[0], args, p.cwd?.(out) ?? work, more);
  const files = {};
  if (p.files) {
    for (const f of readdirSync(out, { recursive: true, withFileTypes: true })) {
      if (!f.isFile()) continue;
      const path = join(f.parentPath, f.name);
      files[relative(out, path).replaceAll('\\', '/')] = createHash('sha256').update(readFileSync(path)).digest('hex');
    }
  }
  return { ...r, ...timesOf(p, r.stdout), files };
}

// The first difference between `got` and the reference `want`; empty when there is none.
function difference(want, got) {
  if (got.status !== want.status) return `exit ${got.status}, node ${want.status}: ${firstLine(got.stderr)}`;
  if (got.stdout !== want.stdout) {
    const [a, b] = [want.stdout.split('\n'), got.stdout.split('\n')];
    const at = a.findIndex((l, i) => l !== b[i]);
    return at < 0 ? 'more lines than node' : `line ${at + 1}: ${cut(b[at] ?? '(nothing)')} | node: ${cut(a[at])}`;
  }
  const names = [...new Set([...Object.keys(want.files), ...Object.keys(got.files)])];
  const other = names.filter((f) => want.files[f] !== got.files[f]);
  return other.length ? `${other.length} of ${names.length} files differ: ${other.slice(0, 3).join(', ')}` : '';
}
const cut = (s) => (s.length > 160 ? `${s.slice(0, 160)}...` : s);
const firstLine = (s) => cut(s.split('\n').find((l) => l.trim() && !/^(load-stats|warning)/.test(l)) ?? '');

// ---- the units ----

const pool = async (jobs, body, width = Math.min(8, availableParallelism())) => {
  const left = [...jobs];
  await Promise.all(Array.from({ length: width }, async () => {
    while (left.length) await body(left.shift());
  }));
};
const start = ([cmd, ...first], args) => new Promise((done) => {
  const child = spawn(cmd, [...first, ...args], { cwd: work, env, stdio: ['ignore', 'pipe', 'pipe'] });
  let text = '';
  for (const s of [child.stdout, child.stderr]) s.setEncoding('utf8').on('data', (d) => { text += d; });
  child.on('close', (status, signal) => done({ status: status ?? signal, text }));
});

// The files that a program loads, from its reference run: [name from `work`, format].
async function loaded(p) {
  const log = join(work, 'files', `${p.name}.txt`);
  mkdirSync(dirname(log), { recursive: true });
  writeFileSync(log, '');
  await run(p, 'record', [...command(MODES.node), '--import', `file://${join(here, 'record.mjs').replaceAll('\\', '/')}`], { more: { AOT_GATE_FILES: log } });
  const all = new Map(readFileSync(log, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)));
  return [...all].map(([f, format]) => [relative(work, f).replaceAll('\\', '/'), format]).filter(([f]) => !f.startsWith('..'));
}

// Makes the units of `p` for the mode `name`: { dir, bytes, text, ms, bad: [why a file has no unit], none: [files with no unit form] }.
async function build(p, name) {
  const m = MODES[name];
  const dir = join(work, 'units', name, p.name);
  const units = [];
  const made = { dir, bytes: 0, text: 0, ms: 0, bad: [], none: [] };
  const flags = [...m.units];
  if (m.facts) {
    const file = join(work, 'facts', name, `${p.name}.facts`);
    mkdirSync(dirname(file), { recursive: true });
    const r = m.facts === 'run' ? await run(p, `train-${name}`, [...command(MODES.t0), '--facts-out', file]) :
      await start(tool(opt.ep9c), ['link', fileOf(p), '--module', '-o', file]);
    if (existsSync(file)) flags.push('--facts', file);
    else made.bad.push(`no facts of the ${m.facts}: ${firstLine(r.stderr ?? r.text)}`);
    made.facts = existsSync(file) ? statSync(file).size : 0;
  }
  const at = performance.now();
  await pool(p.loads, async ([file, format]) => {
    if (format === 'json' || format === 'builtin') return;
    if (!format.startsWith('module')) return void made.none.push(file);
    const unit = `${file}.ep9u`;
    mkdirSync(dirname(join(dir, unit)), { recursive: true });
    const r = await start(tool(opt.ep9c), ['build', ...flags, `./${file}`, '--module', '-o', join(dir, unit)]);
    if (r.status !== 0) {
      made.bad.push(`${file}: ${cut(r.text.split('\n').find((l) => l && !/warning/.test(l)) ?? `exit ${r.status}`)}`);
      return;
    }
    made.bytes += statSync(join(dir, unit)).size;
    made.text += statSync(join(work, file)).size;
    units.push({ file, unit });
  });
  made.ms = performance.now() - at;
  units.sort((a, b) => (a.file < b.file ? -1 : 1));
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, 'units.json'), JSON.stringify({ format: 'ep9-units', version: 1, goal: 'module', root: '../../..', units }, null, 1));
  made.units = units.length;
  return made;
}

// ---- how much native code ran ----

// The counters of a run with --load-stats (and --tier-report): the last value of each.
function counters(text) {
  const last = (pattern) => [...text.matchAll(pattern)].at(-1);
  const c = { compiles: Number(last(/^load-stats: compiles (\d+)$/gm)?.[1] ?? NaN), units: {} };
  for (const [, outcome, file] of text.matchAll(/^load-stats: unit (\S+) (.*)$/gm)) c.units[file] = outcome;
  const jit = last(/\bt1 compiled=(\d+).*?\btext=(\d+)/g);
  if (jit) c.t1 = { functions: Number(jit[1]), text: Number(jit[2]) };
  const opt = last(/\bt2 compiled=(\d+)(?:.*?\btext=(\d+))?/g);
  // A run in which no function got that far has no line of the second JIT.
  if (!opt && jit) c.t2 = { functions: 0, text: 0 };
  if (opt) c.t2 = { functions: Number(opt[1]), text: Number(opt[2] ?? 0), causes: last(/\bt2 compiled=.*?\bcauses=(\S+)/g)?.[1] };
  const native = [...text.matchAll(/^load-stats: native-(\w+) (\d+)$/gm)];
  if (native.length) c.native = Object.fromEntries(native.map(([, k, v]) => [k, Number(v)]));
  return c;
}

// Runs `p` under `perf`: [the run, the share of the samples outside of the files of the engine, the system and its
// libraries].
const cycles = /^\d+,/m.test((opt.perf && spawnSync('perf', ['stat', '-x,', '-e', 'cycles:u', 'true'], { encoding: 'utf8' }).stderr) || '');
async function underPerf(p, name, cmd) {
  const data = join(work, `perf-${name}-${p.name}.data`);
  const r = await run(p, name, ['perf', 'record', '-q', '-F', '2000', '-e', cycles ? 'cycles:u' : 'cpu-clock:u', '-o', data, '--', ...cmd]);
  const report = await spawned('perf', ['report', '-i', data, '--stdio', '-q', '--sort=dso', '-F', 'overhead,dso'], work);
  rmSync(data, { force: true });
  let [native, all] = [0, 0];
  for (const [, part, dso] of report.stdout.matchAll(/^\s*([\d.]+)%\s+(.*?)\s*$/gm)) {
    all += Number(part);
    const engine = [opt.ep9, opt.jitless, process.execPath].filter(Boolean).some((e) => basename(e) === dso);
    if (!engine && !/^(\[(kernel|vdso|vsyscall|unknown)|ld-|lib)/.test(dso)) native += Number(part);
  }
  return [r, all > 0 ? native / all : null];
}

// ---- the gate ----

const state = Object.fromEntries(modes.map((m) => [m, notBuilt(m)]));
const live = modes.filter((m) => !state[m]);
for (const m of modes) if (state[m]) console.log(`mode ${m}: NOT BUILT (${state[m]})`);
const result = {}; // program ─► mode ─► { verdict, why, native, ... }
const reference = {};

const since = performance.now();
const say = (line) => console.log(`[${((performance.now() - since) / 1000).toFixed(0).padStart(4)} s] ${line}`);

const jobs = Math.max(1, Number(opt.jobs));
for (const p of programs) result[p.name] = {};
await pool(programs, async (p) => {
  reference[p.name] = await run(p, 'node', command(MODES.node));
  const r = reference[p.name];
  if (r.status !== p.status) stop(`node itself fails on ${p.name}: exit ${r.status}: ${firstLine(r.stderr)}`);
  const again = difference(r, await run(p, 'node-2', command(MODES.node)));
  if (again) stop(`${p.name} has not the same output twice in node: ${again}`);
  p.loads = await loaded(p);
}, jobs);
say(`node ran the ${programs.length} programs`);

// The check of one program in one mode: the units, one run with the counters on, the output, the verdict.
async function check(p, name, cell) {
  const m = MODES[name];
  const cmd = [...command(m), ...m.args];
  if (m.units) {
    const made = await build(p, name);
    cell.build = { units: made.units, bytes: made.bytes, text: made.text, ms: made.ms, none: made.none, facts: made.facts };
    if (made.bad.length || made.units === 0) {
      cell.verdict = 'NO UNIT';
      cell.why = made.bad[0] ?? `no unit form: ${made.none.length} CommonJS files (${made.none[0]})`;
      if (made.bad.length > 1) cell.why += ` (and ${made.bad.length - 1} more)`;
      return;
    }
    cmd.push('--unit-dir', made.dir);
  }
  cell.command = cmd;
  if (m.engine === 'node') {
    cell.check = name === 'node' ? reference[p.name] : await run(p, name, cmd, { plain: m.plain });
    cell.why = difference(reference[p.name], cell.check);
    if (cell.why) cell.verdict = 'FAIL';
    return;
  }
  // The counters: a run of its own, so they cost no measured run anything.
  const counted = [...cmd, '--load-stats', ...(m.report ?? [])];
  const [r, part] = opt.perf && p.hot ? await underPerf(p, name, counted) : [await run(p, name, counted)];
  cell.check = r;
  if (part !== undefined) {
    cell.share = part;
    cell.check = { ...r, wall: undefined }; // The time of `perf` is in it, about 0.3 s.
  }
  cell.counters = counters(r.stderr);
  const other = difference(reference[p.name], r);
  if (other) {
    cell.verdict = 'FAIL';
    cell.why = other;
    return;
  }
  if (m.units) {
    const bad = Object.entries(cell.counters.units).filter(([, o]) => o !== 'load' && (o !== 'native-n/a' || (m.native && (m.hybrid || !m.report))));
    const asked = Object.keys(cell.counters.units).length;
    if (bad.length) {
      cell.verdict = 'FALLBACK';
      cell.why = `unit ${bad[0][1]}: ${bad[0][0]}: ${firstLine(r.stderr.replace(/^warning: /gm, ''))}`;
    } else if (cell.counters.compiles > 0) {
      cell.verdict = 'FALLBACK';
      const none = cell.build.none;
      cell.why = `${cell.counters.compiles} files compiled from their text, ${asked} units used` +
        (none.length ? `; no unit form for ${none.length} CommonJS files (${none[0]})` : '');
    }
  }
  if (m.native && cell.verdict === 'PASS' && p.hot) {
    const c = cell.counters;
    const units = m.hybrid || (m.units && !m.report);
    const functions = units ? (m.opt ? c.native?.opt : c.native?.functions) : m.opt ? c.t2?.functions : c.t1?.functions;
    // Code that is installed is not yet code that runs: the engine says into how many functions it went (0: no native code ran).
    const idle = units && c.native?.entered === 0;
    const entered = idle ? 0 : functions;
    if (entered === undefined && cell.share == null) [cell.verdict, cell.why] = ['NOT PROVEN', 'no counter of native code, and no --perf'];
    else if (functions && (idle || cell.share === 0)) [cell.verdict, cell.why] = ['NO NATIVE', `${functions} functions have native code, and none of it ran`];
    else if (!entered && !(cell.share > 0.01 && !m.opt)) {
      [cell.verdict, cell.why] = ['NO NATIVE', `the program runs, but no ${m.opt ? 'optimized' : 'native'} code${c.t2?.causes ? ` (refused, cause:functions ${c.t2.causes})` : ''}`];
    }
  }
}

for (const p of programs) for (const name of live) result[p.name][name] = { verdict: 'PASS', why: '', runs: [] };
await pool(live.flatMap((name) => programs.map((p) => [p, name])), async ([p, name]) => {
  const cell = result[p.name][name];
  await check(p, name, cell);
  say(`${name} ${p.name}: ${cell.verdict}${cell.why && `: ${cell.why}`}`);
}, jobs);

// The measured runs, the modes in turn, each run with another order. Every output is compared too.
const extra = opt.extra.map((e) => [e.slice(0, e.indexOf('=')), e.slice(e.indexOf('=') + 1)]);
// With no measured run nothing of another engine is compared, so it does not pass.
for (const p of programs) for (const [name] of extra) result[p.name][name] = { verdict: runs > 0 ? 'PASS' : 'NONE', why: '', runs: [] };
const load = loadavg()[0];
for (let i = 0; i < runs; i++) {
  for (const p of programs) {
    const names = [...live, ...extra.map(([name]) => name)].filter((n) => result[p.name][n].verdict !== 'NO UNIT');
    for (let k = 0; k < names.length; k++) {
      const name = names[(i + k) % names.length];
      const cell = result[p.name][name];
      if (cell.runs.some((r) => r.status === 'timeout')) continue;
      const words = extra.find(([n]) => n === name)?.[1];
      if (words) {
        const cmd = words.split(' ').map((w) => w.replaceAll('{name}', p.name.replace(/^lie-cost-\d$/, 'lie-cost')));
        if (cmd[0].includes('/') && !existsSync(cmd[0])) {
          cell.verdict = 'NONE';
          continue;
        }
        cell.runs.push(await runExtra(p, cmd));
      } else cell.runs.push(await run(p, name, cell.command, { plain: MODES[name].plain }));
      const other = difference(reference[p.name], cell.runs.at(-1));
      if (other && cell.verdict !== 'FAIL') [cell.verdict, cell.why] = ['FAIL', other];
    }
  }
}

// Another engine: {file} is the program; a command without it is the program as one binary.
async function runExtra(p, cmd) {
  if (cmd.includes('{file}')) {
    const at = cmd.indexOf('{file}');
    return run(p, 'extra', cmd.slice(0, at));
  }
  const r = await spawned(cmd[0], [...cmd.slice(1), ...p.args], work);
  return { ...r, ...timesOf(p, r.stdout), files: {} };
}

// ---- the report ----

const median = (a) => {
  const s = [...a].sort((x, y) => x - y);
  return s.length === 0 ? null : s.length % 2 ? s[s.length >> 1] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2;
};
for (const p of programs) {
  for (const cell of Object.values(result[p.name])) {
    // With no measured run the times are those of the check: a look, no measurement.
    if (cell.runs.length === 0 && cell.check) cell.runs = [cell.check];
    delete cell.check;
    const rounds = cell.runs.flatMap((r) => r.rounds);
    cell.whole = median(cell.runs.map((r) => r.wall).filter((x) => x !== undefined));
    cell.best = rounds.length ? Math.min(...rounds) : null;
    cell.first = median(cell.runs.map((r) => r.rounds[0]).filter((x) => x !== undefined));
    cell.runs = cell.runs.map((r) => ({ wall: r.wall, rounds: r.rounds }));
    delete cell.command;
  }
}
const git = (...args) => spawnSync('git', ['-C', root, ...args], { encoding: 'utf8' }).stdout?.trim() ?? '';
const knownLines = existsSync(opt.known) ? readFileSync(opt.known, 'utf8').split(/\r?\n/).filter((l) => l && !l.startsWith('#')) : [];
const known = new Map(knownLines.map((l) => { const [m, p, verdict, ...why] = l.split(/\s+/); return [`${m} ${p}`, { verdict, why: why.join(' ') }]; }));
const failures = [];
const gone = [];
for (const p of programs) {
  for (const m of live) {
    const cell = result[p.name][m];
    const line = known.get(`${m} ${p.name}`) ?? known.get(`* ${p.name}`);
    if (cell.verdict === 'PASS') {
      if (known.has(`${m} ${p.name}`)) gone.push(`${m} ${p.name}`);
    } else if (line?.verdict === cell.verdict.replaceAll(' ', '-')) cell.known = line.why;
    else failures.push(`${m} ${p.name}: ${cell.verdict}: ${cell.why}`);
  }
}
for (const m of list(opt.must)) if (state[m] || !modes.includes(m)) failures.push(`${m}: NOT BUILT: ${state[m] || 'not in --modes'}`);
const report = {
  tool: 'tools/aot-gate/run.mjs', form: 1,
  commit: git('rev-parse', 'HEAD'), dirty: git('status', '--porcelain', '--untracked-files=no') !== '',
  engine: help(opt.ep9, '--version').trim().split('\n').slice(0, 3).join('; '),
  node: process.version, cpu: `${cpus()[0]?.model ?? '?'} (${process.platform}-${process.arch})`, load, runs, strip: opt.strip,
  modes: Object.fromEntries(modes.map((m) => [m, { what: MODES[m].what, state: state[m] ? `NOT BUILT: ${state[m]}` : 'built' }])),
  extra: Object.fromEntries(extra), programs: programs.map((p) => ({ name: p.name, group: p.group, rounds: !!p.rounds, files: p.loads.length })),
  result, failures, gone,
};
if (opt.out) {
  mkdirSync(dirname(resolve(opt.out)), { recursive: true });
  writeFileSync(opt.out, `${JSON.stringify(report, null, 1)}\n`);
}
const text = tableOf(report);
if (opt.table) writeFileSync(opt.table, text);
console.log(text);
for (const f of failures) console.log(`FAILED ${f}`);
for (const g of gone) console.log(`GONE ${g}: take its line out of ${basename(opt.known)}`);
console.log(`aot-gate: ${programs.length} programs, ${live.length} modes, ${failures.length} failures, ${known.size} known, ` +
  `${modes.length - live.length} modes not built${modes.length - live.length ? ` (${modes.filter((m) => state[m]).join(', ')})` : ''}`);
process.exitCode = failures.length === 0 && (gone.length === 0 || !opt.strict) ? 0 : 1;
