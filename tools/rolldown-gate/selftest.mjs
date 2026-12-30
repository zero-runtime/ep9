// The test of run.mjs: does the gate see an engine that is wrong? The engine is this file: node, with one
// fault for each program. No ep9 is needed.
//
//   selftest.mjs ─► run.mjs --ep9 selftest.mjs ─► node + the library: the tape
//        ▲               │                    └─► selftest.mjs run <program>: node + the tape + the fault
//        └── its lines ──┘                                          (the variable SELFTEST_FAULTS)
//
// usage: node tools/rolldown-gate/selftest.mjs   (after scripts/sync-npm-pins.sh rolldown-gate; 1 minute)
// Status: 0 = each fault gives the lines and the status that the list `CASES` says, 1 = not.
import { spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire, registerHooks } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const self = fileURLToPath(import.meta.url);

// ---- the engine ----

// What a wrong engine does. A step is a line `<step> => <JSON>` of console.log.
function fault(name) {
  const { log } = console;
  const atEnd = (f) => process.on('exit', f);
  let first = true;
  const onFirst = (f) => {
    console.log = (line) => {
      if (first) f(line);
      else log(line);
      first = false;
    };
  };
  const step = (line) => line.split(' => ')[0];
  // Every step is equal, and then ..
  if (name === 'crash') atEnd(() => (process.platform === 'win32' ? process.reallyExit(0xC0000005 | 0) : process.kill(process.pid, 'SIGKILL')));
  else if (name === 'hang') setInterval(() => {}, 1000);
  else if (name === 'late') setTimeout(() => {}, 9000); // (run.mjs counts from the last call of the library, 5 s)
  else if (name === 'status') atEnd(() => { process.exitCode = 1; });
  else if (name === 'more') atEnd(() => log('one step more => 1'));
  else if (name === 'stderr') atEnd(() => console.error('a warning'));
  // .. the exit handlers do not run, or there is no report at all.
  else if (name === 'no handlers') {
    const { on } = process;
    process.on = function(event, f) { return event === 'exit' ? this : on.call(this, event, f); };
  } else if (name === 'no report') delete process.env.GATE_REPORT;
  // The first step is wrong.
  else if (name === 'value') onFirst((line) => log(`${step(line)} => 0`));
  else if (name === 'error') onFirst((line) => log(`${step(line)} => throws Error`));
  else if (name === 'missing') onFirst(() => {});
  else if (name === 'order') {
    let held;
    console.log = (line) => {
      if (held === undefined && first) held = line;
      else {
        log(line);
        if (first) log(held);
        first = false;
      }
    };
  // Two calls of the library come in the other order; the program prints the same.
  } else if (name === 'calls') {
    const { BindingMagicString: { prototype } } = createRequire(import.meta.url)(process.env.NAPI_RS_NATIVE_LIBRARY_PATH);
    const { append, prepend } = prototype;
    let held;
    prototype.append = function(text) {
      if (text !== '!') return append.call(this, text);
      held = text;
      return this;
    };
    prototype.prepend = function(text) {
      const r = prepend.call(this, text);
      if (held !== undefined) append.call(this, held);
      held = undefined;
      return r;
    };
  // The hook `banner` gives the library another answer; the program prints the same.
  } else if (name === 'answer') {
    registerHooks({
      load(url, context, next) {
        const r = next(url, context);
        return url.endsWith('/rolldown.mjs') ? { ...r, source: String(r.source).replace('banner(c) { return `', 'banner(c) { return `x') } : r;
      },
    });
  // The last step fails at its import, so its calls of the library never come.
  } else if (name === 'stops') {
    registerHooks({
      resolve(specifier, context, next) {
        if (specifier === '@vitejs/plugin-vue') throw new Error('no such module');
        return next(specifier, context);
      },
    });
  // The hook `banner` never answers, so the library waits for ever.
  } else if (name === 'waits') {
    registerHooks({
      load(url, context, next) {
        const r = next(url, context);
        return url.endsWith('/rolldown.mjs') ? { ...r, source: String(r.source).replace('banner(c) { return `', 'async banner(c) { await new Promise(() => {}); return `') } : r;
      },
    });
  } else throw new Error(`no fault ${name}`);
}

async function engine(args) {
  const mode = args[0].startsWith('--tier=') ? 'T1' : 'T0';
  if (mode === 'T1') args.shift();
  const faults = JSON.parse(process.env.SELFTEST_FAULTS);
  const program = [args[0].split(/[\\/]/).at(-1), ...args.slice(1)].join(' ');
  const name = faults[`${mode} ${program}`] ?? faults[program];
  process.argv.splice(1, process.argv.length, resolve(args[0]), ...args.slice(1));
  if (name) fault(name);
  await import(pathToFileURL(resolve(args[0])));
}

// ---- the test ----

const [UTILS, SMALL, POLY, HOOKS] = ['utils', 'load @rolldown/pluginutils', 'load @rolldown/plugin-node-polyfills', 'hooks @rolldown/pluginutils'];
const PROGRAMS = {
  [UTILS]: 'utils.mjs', builds: 'rolldown.mjs', [HOOKS]: 'pluginutils.mjs', 'cli: --version': 'cli.mjs --version',
  [SMALL]: 'load.mjs @rolldown/pluginutils @rolldown/pluginutils/filter', [POLY]: 'load.mjs @rolldown/plugin-node-polyfills',
};
const FIRST = '@rolldown/pluginutils'; // the first step of SMALL
const NEW = 'NEW DIFFERENCE';
const DEAD = 'A CRASH OR NO END';
const STARTS = 'THE PROGRAM STARTS NOW';
const EQUAL = 'EQUAL NOW (or no step at all)';
// Each case: its name, the fault of each program (`T1 <program>`: in T1 only), what the list of known
// failures says, the status, and the lines with a difference. `args`: more options of run.mjs.
const CASES = [
  { name: 'no fault', faults: { [UTILS]: '', builds: '', [SMALL]: '', 'cli: --version': '' }, status: 0, lines: [] },
  { name: 'every step is equal, but the engine is wrong',
    faults: { [UTILS]: 'calls', builds: 'answer', [SMALL]: 'stderr', [POLY]: 'more', [HOOKS]: 'status', 'cli: --version': 'late' }, status: 1,
    lines: [`${NEW} (T0) ${UTILS}: (tape) [calls]`, `${NEW} (T0) builds: (tape) [calls]`, `${NEW} (T0) ${SMALL}: (stderr) [text]`, `${NEW} (T0) ${POLY}: (more) [text]`,
      `${NEW} (T0) ${HOOKS}: (end) [status 1]`, `${NEW} (T0) cli: --version [late]`] },
  { name: 'the same faults on the list', faults: { [UTILS]: 'calls', [SMALL]: 'stderr', [POLY]: 'more', [HOOKS]: 'status' }, status: 0, lines: [],
    known: [`${UTILS}: (tape) [calls]`, `${SMALL}: (stderr) [text]`, `${POLY}: (more) [text]`, `${HOOKS}: (end) [status 1]`] },
  { name: 'steps that differ', faults: { [UTILS]: 'missing', [SMALL]: 'error', [HOOKS]: 'order' }, status: 1,
    lines: [`${NEW} (T0) ${UTILS}: parseSync a.js [missing]`, `${NEW} (T0) ${SMALL}: ${FIRST} [error]`, `${NEW} (T0) ${HOOKS}: (order) [text]`] },
  { name: 'a crash and no report are never known', faults: { [UTILS]: 'no handlers', [SMALL]: 'crash', builds: 'no report', 'cli: --version': 'crash' }, status: 1,
    known: [`${UTILS}: *`, `${SMALL}: *`, 'builds: *', 'builds: (tape) [no library]', 'builds: (crash) [crash]', 'cli: --version [crash]'],
    lines: [`${DEAD} (T0) ${UTILS}: (crash)`, `${DEAD} (T0) ${SMALL}: (crash)`, `${DEAD} (T0) builds: (crash)`, `${DEAD} (T0) cli: --version`,
      `${STARTS}: ${UTILS}: *`, `${STARTS}: ${SMALL}: *`, `${STARTS}: builds: *`, `${EQUAL}: builds: (tape)`] },
  // (the limit holds for the run of node too, which takes above 3 s on a busy Windows machine)
  { name: 'no end is never known', faults: { [SMALL]: 'hang' }, status: 1, args: ['--minutes', '0.2'], known: [`${SMALL}: *`, `${SMALL}: (crash) [crash]`], lines: [`${DEAD} (T0) ${SMALL}: (crash)`, `${STARTS}: ${SMALL}: *`] },
  { name: 'a program that stops early has an end', faults: { builds: 'stops' }, status: 1, lines: [`${NEW} (T0) builds: with plugin-vue [error]`, `${NEW} (T0) builds: (tape) [calls]`] },
  { name: 'a wait for the library with no end is never known', faults: { builds: 'waits' }, status: 1, known: ['builds: *', 'builds: (crash) [crash]'], lines: [`${DEAD} (T0) builds: (crash)`, `${STARTS}: builds: *`] },
  { name: 'known in another way', faults: { [SMALL]: 'error' }, status: 1, known: [`${SMALL}: ${FIRST} [value]`], lines: [`${NEW} (T0) ${SMALL}: ${FIRST} [error], on the list as [value]`] },
  { name: 'in T1 only', faults: { [`T1 ${SMALL}`]: 'value' }, status: 1, args: ['--mode', 'T0,T1'], known: [], lines: [`${NEW} (T1) T1 ${SMALL}: ${FIRST} [value]`] },
  { name: 'in T1 in another way', faults: { [`T0 ${SMALL}`]: 'value', [`T1 ${SMALL}`]: 'error' }, status: 1, args: ['--mode', 'T0,T1'], known: [`${SMALL}: ${FIRST} [value]`],
    lines: [`${NEW} (T0) T0 ${SMALL}: ${FIRST} [value]`, `${NEW} (T1) T1 ${SMALL}: ${FIRST} [error]`] },
  { name: 'a line too much', faults: { [SMALL]: '' }, status: 0, known: [`${SMALL}: ${FIRST} [value]`], lines: [`${EQUAL}: ${SMALL}: ${FIRST}`] },
  { name: 'a line too much, --strict', faults: { [SMALL]: '' }, status: 1, args: ['--strict'], known: [`${SMALL}: ${FIRST} [value]`], lines: [`${EQUAL}: ${SMALL}: ${FIRST}`] },
  { name: 'a line with no kind', faults: { [SMALL]: '' }, status: 2, known: [`${SMALL}: ${FIRST}`], lines: [] },
  { name: 'an error of node that throws.txt does not name', faults: { [HOOKS]: '' }, status: 2, throws: (text) => text.replaceAll(`${HOOKS}: `, '# '), lines: [] },
  { name: 'no error of node where throws.txt names one', faults: { [SMALL]: '' }, status: 2, throws: (text) => `${text}${SMALL}: ${FIRST}\n`, lines: [] },
];

function test() {
  const here = dirname(self);
  const dir = resolve(here, '../../target/rolldown-gate-selftest');
  mkdirSync(dir, { recursive: true });
  let bad = 0;
  for (const c of CASES) {
    const [knownFile, throwsFile] = ['known.txt', 'throws.txt'].map((f) => join(dir, f));
    writeFileSync(knownFile, (c.known ?? []).map((l) => `${l}  # self test\n`).join(''));
    const throws = readFileSync(join(here, 'throws.txt'), 'utf8');
    writeFileSync(throwsFile, c.throws ? c.throws(throws) : throws);
    const named = Object.entries(c.faults).map(([k, f]) => [k.replace(/^T[01] /, ''), k.match(/^T[01] /)?.[0] ?? '', f]);
    const faults = Object.fromEntries(named.map(([test, mode, f]) => [`${mode}${PROGRAMS[test]}`, f]));
    const r = spawnSync(process.execPath, [join(here, 'run.mjs'), '--ep9', self, '--no-pair', '--work', join(dir, 'work'), '--known', knownFile, '--throws', throwsFile,
      '--jobs', '4', '--only', [...new Set(named.map(([test]) => test))].join(','), ...(c.args ?? [])],
    { encoding: 'utf8', env: { ...process.env, SELFTEST_FAULTS: JSON.stringify(faults) } });
    const lines = r.stdout.split('\n').filter((l) => /^(NEW DIFFERENCE|A CRASH OR NO END|EQUAL NOW|THE PROGRAM STARTS NOW)/.test(l));
    const good = r.status === c.status && [...lines].sort().join('\n') === [...c.lines].sort().join('\n');
    console.log(`${good ? 'ok' : 'WRONG'}  ${c.name}`);
    if (good) continue;
    bad++;
    console.log(`  status ${r.status}, expected ${c.status}\n  lines\n${lines.join('\n')}\n  expected\n${c.lines.join('\n')}\n${r.stdout}\n${r.stderr}`);
  }
  rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
  console.log(`rolldown-gate selftest: ${CASES.length - bad} of ${CASES.length} cases are good`);
  process.exitCode = bad > 0 ? 1 : 0;
}

if (process.argv[2] === 'run') await engine(process.argv.slice(3));
else test();
