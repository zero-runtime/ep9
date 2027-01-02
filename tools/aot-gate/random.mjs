// The random test of ahead-of-time code: random programs in each mode, with the facts of a run, with facts that are
// wrong, with facts of another program, and with units that do not fit. Facts are guesses and a unit is a copy: none
// of them may change what a program prints.
//
//   random_programs (ep9_opt) ─► a program ─► node, and ep9 from the text (T0): the reference
//     ─► from the text: T1, forced T1, T2, forced T2                         each one that is built
//     ─► a training run ─► facts ─► wrong_facts (ep9_facts), --wrong seeds ─┐
//     ─► the facts of the program before, no facts ─────────────────────────┴─► ep9c build ─► run
//     ─► the native units again with the JIT beside them (--hybrid), with each tier, also forced
//     ─► damaged units: the unit of another program under this name, one byte changed, cut, of an older text
//        ─► the run says it (a warning), compiles the text, and prints the same
//
// usage: node tools/aot-gate/random.mjs --ep9 <ep9> --ep9c <ep9c> --programs-tool <random_programs> --facts-tool <wrong_facts> [options]
//   --jitless <path>   the ep9 with no JIT, for native units, when `ep9 run` has no --jitless
//   --count <n>        programs (default 200)      --first <seed>   the first one (default 1)
//   --wrong <n>        wrong facts files for each program (default 3)
//   --seconds <n>      start no program after this time (default: no limit)
//   --work <dir>       default target/aot-random; the files of a program that fails stay there
//   --must <list>      parts that have to run (t1, t2, units, native, optimized, hybrid): one that is not built is a failure
// Status: 0 = no difference; 1 = a difference; 2 = usage. Network: none.
import { spawn, spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { availableParallelism } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { MODES } from './modes.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
function stop(message) {
  console.error(`aot-random: ${message}`);
  process.exit(2);
}
const str = (value) => ({ type: 'string', default: value });
let opt;
try {
  opt = parseArgs({
    options: {
      ep9: { type: 'string' }, ep9c: { type: 'string' }, jitless: { type: 'string' }, 'programs-tool': { type: 'string' }, 'facts-tool': { type: 'string' },
      count: str('200'), first: str('1'), wrong: str('3'), seconds: str('0'), must: str(''), work: str(join(root, 'target', 'aot-random')),
    },
  }).values;
} catch (e) {
  stop(e.message);
}
for (const key of ['ep9', 'ep9c', 'programs-tool', 'facts-tool']) {
  if (!opt[key]) stop(`--${key} <path> is missing`);
  opt[key] = resolve(opt[key]);
  if (!existsSync(opt[key])) stop(`there is no ${opt[key]}`);
}
if (opt.jitless) opt.jitless = resolve(opt.jitless);
const work = resolve(opt.work);
const mark = join(work, '.aot-random');
if (existsSync(work) && !existsSync(mark)) stop(`${work} is there and not made by this script`);
rmSync(work, { recursive: true, force: true });
mkdirSync(join(work, 'src'), { recursive: true });
writeFileSync(mark, '');
writeFileSync(join(work, 'src', 'package.json'), '{ "type": "module" }\n');

const env = { ...process.env, EP9_CODE_CACHE: 'off', NO_COLOR: '1' };
for (const key of ['CI', 'NODE_OPTIONS', 'FORCE_COLOR', 'GITHUB_ACTIONS', 'PORT']) delete env[key];
const help = (...cmd) => {
  const r = spawnSync(cmd[0], cmd.slice(1), { encoding: 'utf8', env });
  return `${r.stdout}\n${r.stderr}`;
};
const HELP = { ep9: help(opt.ep9, 'run', '--help'), ep9c: help(opt.ep9c, '--help') };
const has = (mode) => (MODES[mode].needs ?? []).every(([tool, flag]) => flag.test(HELP[tool]));
const nojit = /--jitless/.test(HELP.ep9) ? [opt.ep9, 'run', '--jitless'] : opt.jitless && [opt.jitless, 'run'];
const facts = /--facts-out/.test(HELP.ep9) && /--facts\b/.test(HELP.ep9c);
// All functions of the facts, also those that gain nothing: with `--opt` alone these small programs have few.
const force = /--force-opt\b/.test(HELP.ep9c);
const whole = has('opt-link');
const parts = { t1: has('t1'), t2: has('t2'), units: true, native: has('baseline') && !!nojit, optimized: has('opt-facts') && facts && !!nojit, hybrid: has('hybrid-t1') };
// Forced: each function that has no optimized code of its unit goes through the JIT, so a small program sees each change.
const HYBRID = ['--force-tier=opt', '--force-tier=baseline', '--tier=opt', '--tier=baseline'];
for (const m of opt.must.split(',').filter(Boolean)) if (!parts[m]) stop(`${m} is not built, and --must names it`);

const run = (cmd) => new Promise((done) => {
  const child = spawn(cmd[0], cmd.slice(1), { cwd: work, env, stdio: ['ignore', 'pipe', 'pipe'] });
  const text = { out: '', err: '' };
  child.stdout.setEncoding('utf8').on('data', (d) => { text.out += d; });
  child.stderr.setEncoding('utf8').on('data', (d) => { text.err += d; });
  const guard = setTimeout(() => child.kill('SIGKILL'), 60_000);
  child.on('close', (status, signal) => {
    clearTimeout(guard);
    done({ status: status ?? signal, ...text });
  });
});

const seen = { programs: 0, runs: 0, failed: 0, refused: 0, ran: {}, native: 0, opt: 0, exits: 0, changed: 0, nodeDiffers: 0, nodeJit: 0 };
const failures = [];

// Runs `cmd` on the program and compares it with `want`. `warns`: a warning has to be there (`true`), or none may be.
async function check(name, what, cmd, want, warns = false) {
  const r = await run(cmd);
  seen.runs++;
  const kind = (seen.ran[what] ??= { runs: 0, different: 0, opt: 0, exits: 0, jit: 0 });
  kind.runs++;
  const count = (key) => Number([...r.err.matchAll(new RegExp(`^load-stats: native-${key} (\\d+)$`, 'gm'))].at(-1)?.[1] ?? 0);
  seen.native += count('entered');
  seen.opt += count('opt');
  seen.exits += count('exits');
  kind.opt += count('opt');
  kind.exits += count('exits');
  for (const [, n] of r.err.matchAll(/\bt[12] compiled=(\d+)/g)) kind.jit += Number(n);
  const warned = /^warning: .*unit/m.test(r.err);
  let why = '';
  if (r.status !== want.status || r.out !== want.out) {
    const [a, b] = [want.out.split('\n'), r.out.split('\n')];
    const at = a.findIndex((l, i) => l !== b[i]);
    why = `exit ${r.status} (${want.status}), line ${at + 1}: ${(b[at] ?? '(nothing)').slice(0, 160)} | wanted: ${(a[at] ?? '(the end)').slice(0, 160)} ${r.err.split('\n')[0].slice(0, 160)}`;
  } else if (warns && !warned) why = 'the unit does not fit, and no warning says it';
  else if (!warns && warned) why = r.err.split('\n').find((l) => l.startsWith('warning'));
  if (why) {
    seen.failed++;
    kind.different++;
    failures.push(`${name}: ${what}: ${why}\n    ${cmd.join(' ')}`);
  }
}

// A unit folder for one file, with the unit bytes that `make` writes.
function folder(name, kind) {
  const dir = join(work, 'units', `${name}-${kind}`);
  mkdirSync(dir, { recursive: true });
  const unit = `${name}.ep9u`;
  writeFileSync(join(dir, 'units.json'), JSON.stringify({ format: 'ep9-units', version: 1, goal: 'module', root: '../..', units: [{ file: `src/${name}.mjs`, unit }] }));
  return { dir, unit: join(dir, unit) };
}

async function program(file, before) {
  const name = file.replace(/\.mjs$/, '');
  const path = join(work, 'src', file);
  const failed = seen.failed;
  const t0 = [opt.ep9, 'run'];
  const want = await run([...t0, path]);
  const unlike = (r) => r.out !== want.out || r.status !== want.status;
  let node = await run([process.execPath, '--no-warnings', path]);
  // The JIT of node can be wrong too: the one of 24.22.1 gives some programs of the kind `queues` another output in some of
  // its runs, and node 26 does not. Then node without its JIT is the reference.
  if (unlike(node)) {
    node = await run([process.execPath, '--no-warnings', '--jitless', path]);
    if (!unlike(node)) seen.nodeJit++;
  }
  // A difference to node from the text is a fault of the engine, not of its ahead-of-time code: it is counted and shown.
  if (unlike(node)) {
    seen.nodeDiffers++;
    failures.push(`${name}: ep9 from the text is not equal to node`);
  }
  if (parts.t1) for (const flag of ['--tier=baseline', '--force-tier=baseline']) await check(name, flag, [...t0, flag, path], want);
  if (parts.t2) for (const flag of ['--tier=opt', '--force-tier=opt']) await check(name, flag, [...t0, flag, path], want);

  const build = async (kind, flags) => {
    const f = folder(name, kind);
    const r = await run([opt.ep9c, 'build', ...flags, path, '--module', '-o', f.unit]);
    if (r.status !== 0) {
      seen.failed++;
      failures.push(`${name}: ${kind}: ep9c: ${r.err.split('\n').find((l) => l && !/warning/.test(l))}`);
      return null;
    }
    return f;
  };
  const plain = await build('bytecode', ['--bytecode']);
  if (plain) {
    await check(name, 'bytecode unit', [...t0, '--unit-dir', plain.dir, path], want);
    if (parts.t1) await check(name, 'bytecode unit, T1', [...t0, '--force-tier=baseline', '--unit-dir', plain.dir, path], want);
  }
  const native = [...nojit ?? [], '--load-stats'];
  const hybrid = [...t0, '--hybrid', '--load-stats', '--tier-report'];
  const units = plain ? [['bytecode', plain]] : [];
  if (parts.native) {
    const f = await build('baseline', ['--baseline']);
    if (f) {
      units.push(['baseline', f]);
      await check(name, 'baseline unit', [...native, '--unit-dir', f.dir, path], want);
      if (parts.hybrid) for (const flag of HYBRID) await check(name, `baseline unit, --hybrid ${flag}`, [...hybrid, flag, '--unit-dir', f.dir, path], want);
    }
  }
  if (parts.optimized) {
    const right = join(work, 'facts', `${name}.facts`);
    mkdirSync(dirname(right), { recursive: true });
    await check(name, 'training run', [...t0, '--facts-out', right, path], want);
    const none = join(work, 'facts', 'none.facts');
    if (!existsSync(none)) writeFileSync(none, '');
    const files = [['facts of a run', right], ['facts of a run, the functions that gain', right], ['no facts', none]];
    if (before) files.push(['facts of another program', join(work, 'facts', `${before.replace(/\.mjs$/, '')}.facts`)]);
    for (let i = 0; i < Number(opt.wrong); i++) {
      const bad = join(work, 'facts', `${name}-wrong-${i}.facts`);
      const r = await run([opt['facts-tool'], right, bad, `${i + 1}`, `${[60, 100, 15][i % 3]}`]);
      if (r.status !== 0) {
        seen.failed++;
        failures.push(`${name}: wrong_facts: ${r.err.split('\n')[0]}`);
        continue;
      }
      seen.changed += [...r.out.matchAll(/ (\d+)(?=,|$)/gm)].reduce((s, [, n]) => s + Number(n), 0);
      files.push([`wrong facts ${i + 1}`, bad]);
    }
    if (whole) files.push(['facts of the whole program', '']);
    for (const [what, facts] of files) {
      if (facts && !existsSync(facts)) continue;
      const take = force && !what.endsWith('that gain') ? '--force-opt' : '--opt';
      const f = await build(`opt-${what.replaceAll(/,? /g, '-')}`, [take, ...(facts ? ['--no-link', '--facts', facts] : [])]);
      if (!f) continue;
      if (what === 'facts of a run') units.push(['optimized', f]);
      await check(name, `optimized unit, ${what.replace(/ \d+$/, '')}`, [...native, '--unit-dir', f.dir, path], want);
      if (parts.hybrid) for (const flag of what.startsWith('wrong') ? HYBRID.slice(0, 1) : HYBRID) await check(name, `optimized unit, ${what.replace(/ \d+$/, '')}, --hybrid ${flag}`, [...hybrid, flag, '--unit-dir', f.dir, path], want);
    }
  }
  // Units that do not fit, of each kind that is built.
  const seed = Number(/\d+/.exec(name)[0]);
  for (const [kind, good] of units) {
    const bytes = readFileSync(good.unit);
    const cmd = (f) => [...(kind === 'bytecode' ? t0 : parts.hybrid && seed % 2 ? [...hybrid, HYBRID[0]] : native), '--unit-dir', f.dir, path];
    const changed = folder(name, `${kind}-byte`);
    const copy = Buffer.from(bytes);
    copy[(seed * 7919) % copy.length] ^= 1 << (seed % 8);
    writeFileSync(changed.unit, copy);
    await check(name, 'one bit changed', cmd(changed), want, true);
    const short = folder(name, `${kind}-cut`);
    writeFileSync(short.unit, bytes.subarray(0, (seed * 104729) % bytes.length));
    await check(name, 'cut', cmd(short), want, true);
    const other = before && join(work, 'units', `${before.replace(/\.mjs$/, '')}-${kind === 'optimized' ? 'opt-facts-of-a-run' : kind}`, `${before.replace(/\.mjs$/, '')}.ep9u`);
    if (other && existsSync(other)) {
      const f = folder(name, `${kind}-other`);
      copyFileSync(other, f.unit);
      await check(name, 'the unit of another program', cmd(f), want, true);
    }
    // The text is a newer one: one more line at the end.
    const text = readFileSync(path, 'utf8');
    writeFileSync(path, `${text}console.log('newer');\n`);
    await check(name, 'a unit of an older text', cmd(good), { status: want.status, out: `${want.out}newer\n` }, true);
    writeFileSync(path, text);
  }
  seen.programs++;
  if (seen.failed === failed) for (const d of readdirSync(join(work, 'units'))) if (d.startsWith(`${name}-`) && !d.endsWith('-bytecode') && !d.endsWith('-baseline') && !d.endsWith('opt-facts-of-a-run')) rmSync(join(work, 'units', d), { recursive: true });
}

const made = spawnSync(opt['programs-tool'], [join(work, 'src'), opt.first, opt.count], { encoding: 'utf8' });
if (made.status !== 0) stop(`random_programs: ${made.stderr}`);
const files = readdirSync(join(work, 'src')).filter((f) => f.endsWith('.mjs')).sort((a, b) => Number(/\d+/.exec(a)[0]) - Number(/\d+/.exec(b)[0]));
const until = Number(opt.seconds) > 0 ? performance.now() + Number(opt.seconds) * 1000 : Infinity;
const lanes = Math.max(1, availableParallelism());
await Promise.all(Array.from({ length: lanes }, async (_, lane) => {
  for (let i = lane; i < files.length && performance.now() < until; i += lanes) await program(files[i], files[i - lanes]);
}));

for (const f of failures.slice(0, 40)) console.log(`FAILED ${f}`);
if (failures.length > 40) console.log(`and ${failures.length - 40} more`);
console.log(`aot-random: parts: ${Object.entries(parts).map(([k, v]) => `${k} ${v ? 'yes' : 'NOT BUILT'}`).join(', ')}`);
// A kind of run with few optimized functions says little about the checks of optimized code.
for (const [what, k] of Object.entries(seen.ran)) console.log(`  ${what}: ${k.runs} runs, ${k.different} different${k.opt || k.exits ? `, ${k.opt} optimized functions, ${k.exits} exits` : ''}${k.jit ? `, ${k.jit} functions of the JIT` : ''}`);
console.log(`aot-random: ${seen.programs} programs, ${seen.runs} runs, ${seen.failed} different; ep9 from the text differs from node: ${seen.nodeDiffers} (and node with its JIT from node without: ${seen.nodeJit}); ` +
  `functions whose native code ran ${seen.native}, optimized ${seen.opt}, exits ${seen.exits}; facts changed ${seen.changed}`);
if (parts.optimized && seen.opt === 0) console.log('FAILED no optimized function ran in any program');
if (parts.native && seen.native === 0) console.log('FAILED no native function ran in any program, or the engine prints no `load-stats: native-entered`');
process.exitCode = failures.length || (parts.optimized && seen.opt === 0) || (parts.native && seen.native === 0) ? 1 : 0;
