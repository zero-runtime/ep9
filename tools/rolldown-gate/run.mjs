// The gate of Rolldown: does ep9 run rolldown 1.6.0, its command line and its official plugins with the output
// of node 24.22.1? By default the native part is a stand-in, so the gate also compares each call of the
// library; with --native ep9 loads the real library through Node-API, as node does.
//
//   node + the real library ─► the lines of a program ─────────────┐
//            └─► the tape (tape.cjs: each call and its answer)     ├─► compare, step by step ─► the table
//   ep9, and node with less JIT (the pair) + the tape ─► the lines ┘
//   (--native: the real library on both sides, and no tape)
//
//   load       every public entry loads and has the same export names
//   hooks      each plugin runs its hooks on fixed inputs (cases/<plugin>.mjs)
//   builds     whole builds, in which the library's calls of the hooks come from the tape
//   cli        rolldown --version, --help, config files of each kind, builds, errors
//   watch      rolldown's watch and the chokidar front of rolldown/utils
//
// usage: node tools/rolldown-gate/run.mjs --ep9 <ep9> [options]  (after scripts/sync-npm-pins.sh rolldown-gate)
//   --ep9 <path>       the ep9 that is tested (its command is `ep9 run`), or a stand-in for it, an .mjs file
//                      that node runs (selftest.mjs)
//   --only <list>      names of tests, or parts of them (default: all; see TESTS); one command line of cli
//                      by its whole name, for example `cli: a build`
//   --mode <list>      T0 (the default flags), T1 (--tier=baseline); default T0
//   --native           the real library in ep9 too (above); the known steps are in known-native.txt
//   --known <file>     the steps that may differ (default: known-failures.txt here; its head has the form)
//   --throws <file>    the steps whose answer in node is an error (default: throws.txt here)
//   --strict           a line of that list whose step is equal is an error, so the list only gets shorter.
//                      Without it (a pull request) it is a warning: work elsewhere can make a step equal
//   --write-known      write the list of this run to --known in place of a check. A line that was there
//                      keeps its reason, a new one gets `?`, which a person replaces
//   --work <dir>       a folder that this script makes and empties (default target/rolldown-gate)
//   --out <file>       the report as JSON
//   --no-pair          no run of the pair: node with the same kind of engine, for its time only (T0: node
//                      --jitless; T1: node with its baseline compiler only)
//   --jobs <n>         tests at the same time (default: 1, for times that can be compared)
//   --minutes <n>      the limit of one program (default 3)
//   --code-cache <dir> the folder of the code cache of ep9 (default off: each program compiles, whatever ran before)
// The node that runs this script is the reference: it must be 24.22.1. The tapes are made anew at each
// run from the pinned library; none is in the repository. A replay in node is a check of the tape.
// What counts as a difference: the text of a step, a step that only one side prints, the order of the
// steps, stderr, the status, the calls of the library (`(tape)`), and a command that ends late.
// A line of the list holds the kind of its difference too (kindOf). A crash, a program that does not end and
// a report of the calls that is missing are never "known". throws.txt names the steps whose answer in node
// is an error: any other error in node is a fault of this kit (a package is missing).
// selftest.mjs is the test of this script: stand-ins for ep9 with one fault each.
// Status: 0 = as the list says, 1 = a new difference (--strict: or a line too much in the list), 2 = usage,
// a missing input, a line of the list with no kind or no reason, a step that throws in node and is not in
// throws.txt, or a tape that node itself does not follow.
// Network: none.
import { spawn } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { availableParallelism } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '../..');
const NODE = 'v24.22.1';
const MODES = { T0: [], T1: ['--tier=baseline'] };
const system = `${{ linux: 'linux', darwin: 'macos', win32: 'windows' }[process.platform]}-${process.arch}`;

function stop(message) {
  console.error(`rolldown-gate: ${message}`);
  process.exit(2);
}

const ROLLDOWN = 'rolldown';
const load = (name, ...entries) => ({ name: `load ${name}`, package: name, program: 'load.mjs', args: entries.length ? entries : [name] });
const hooks = (program, name) => ({ name: `hooks ${name}`, package: name, program });
const TESTS = [
  load(ROLLDOWN, ...['', '/config', '/experimental', '/experimental/runtime', '/filter', '/getLogFilter', '/parseAst', '/plugins', '/utils'].map((e) => ROLLDOWN + e)),
  load('@rolldown/pluginutils', '@rolldown/pluginutils', '@rolldown/pluginutils/filter'),
  load('@rolldown/plugin-babel'),
  load('@rolldown/plugin-emotion'),
  load('@rolldown/plugin-jsx-remove-attributes'),
  load('@rolldown/plugin-node-polyfills'),
  load('@rolldown/plugin-transform-imports'),
  load('@babel/core', '@babel/core', '@babel/preset-react', '@babel/plugin-proposal-decorators'),
  load('@vitejs/plugin-react'),
  load('@vitejs/plugin-vue', '@vitejs/plugin-vue', 'vue/compiler-sfc'),
  hooks('pluginutils.mjs', '@rolldown/pluginutils'),
  hooks('babel.mjs', '@rolldown/plugin-babel'),
  { ...hooks('babel-parallel.mjs', '@rolldown/plugin-babel'), name: 'hooks @rolldown/plugin-babel parallel' },
  hooks('emotion.mjs', '@rolldown/plugin-emotion'),
  hooks('jsx-remove-attributes.mjs', '@rolldown/plugin-jsx-remove-attributes'),
  hooks('node-polyfills.mjs', '@rolldown/plugin-node-polyfills'),
  hooks('transform-imports.mjs', '@rolldown/plugin-transform-imports'),
  hooks('babel-core.mjs', '@babel/core'),
  hooks('react.mjs', '@vitejs/plugin-react'),
  hooks('vue.mjs', '@vitejs/plugin-vue'),
  { name: 'utils', package: ROLLDOWN, program: 'utils.mjs' },
  { name: 'builds', package: ROLLDOWN, program: 'rolldown.mjs' },
  { name: 'watch', package: ROLLDOWN, program: 'watch.mjs' },
  { name: 'cli', package: ROLLDOWN, cli: true },
];

// ---- the options ----

const str = (value) => ({ type: 'string', default: value });
const flag = { type: 'boolean', default: false };
let opt;
try {
  opt = parseArgs({
    options: {
      ep9: { type: 'string' }, only: str(''), mode: str('T0'), native: flag, known: { type: 'string' }, throws: str(join(here, 'throws.txt')), strict: flag, 'write-known': flag,
      work: str(join(root, 'target', 'rolldown-gate')), out: { type: 'string' }, 'no-pair': flag, jobs: str('1'), minutes: str('3'), 'code-cache': str('off'),
    },
  }).values;
} catch (e) {
  stop(e.message);
}
if (!opt.ep9) stop('--ep9 <path> is missing');
opt.known ??= join(here, opt.native ? 'known-native.txt' : 'known-failures.txt');
const ep9 = resolve(opt.ep9);
const UNEVEN = opt.native ? 'two runs of node differ' : 'node itself does not follow the tape';
if (process.version !== NODE) stop(`node is ${process.version}, the reference is ${NODE}`);
if (!existsSync(ep9)) stop(`there is no ${ep9}`);
const modes = opt.mode.split(',');
for (const mode of modes) if (!Object.hasOwn(MODES, mode)) stop(`no mode ${mode}`);
const only = opt.only.split(',').filter(Boolean);
const tests = TESTS.filter((t) => only.length === 0 || only.some((o) => t.name.includes(o) || (t.cli && o.startsWith('cli: '))));
if (tests.length === 0) stop(`no test has a name with ${opt.only}`);
const limit = Number(opt.minutes) * 60_000;
if (opt['write-known'] && only.length > 0) stop('--write-known needs all tests');

// ---- the packages ----

const work = resolve(opt.work);
const mark = join(work, '.rolldown-gate');
if (existsSync(work) && !existsSync(mark)) stop(`${work} is there and not made by this script`);
rmSync(work, { recursive: true, force: true, maxRetries: 5 });
mkdirSync(work, { recursive: true });
writeFileSync(mark, '');
writeFileSync(join(work, 'package.json'), '{ "name": "rolldown-gate", "private": true, "type": "module" }\n');
const pins = readFileSync(join(root, 'third_party', 'npm-pins.txt'), 'utf8').split(/\r?\n/);
let library;
for (const line of readFileSync(join(here, 'tree.txt'), 'utf8').split(/\r?\n/)) {
  if (line === '' || line.startsWith('#')) continue;
  const [place, version, on] = line.split(' ');
  if (on && on !== system) continue;
  const name = place.split('node_modules/').at(-1);
  const pin = pins.find((l) => l.startsWith(`${name} ${version} `)) ?? stop(`third_party/npm-pins.txt has no ${name} ${version}`);
  const dir = join(root, 'third_party', 'npm', `${name.replace('@', '').replace('/', '-')}-${version}`);
  const stamp = join(dir, '.ep9-stamp');
  if (!existsSync(stamp) || readFileSync(stamp, 'utf8').trim() !== pin) stop(`${dir} is not the pin: run bash scripts/sync-npm-pins.sh rolldown-gate`);
  const to = join(work, 'node_modules', place);
  cpSync(dir, to, { recursive: true });
  if (name.startsWith('@rolldown/binding-')) library = join(to, readdirSync(to).find((f) => f.endsWith('.node')));
}
if (!library) stop(`tree.txt has no library of Rolldown for ${system}`);
cpSync(join(here, 'cases'), work, { recursive: true });
const tape = join(work, 'tape.cjs');
cpSync(join(here, 'tape.cjs'), tape);

// ---- one program in one engine ----

// The variables of a CI, of a terminal and of this node change what the programs print or do.
const clean = { ...process.env, EP9_CODE_CACHE: opt['code-cache'] === 'off' ? 'off' : resolve(opt['code-cache']) };
for (const key of Object.keys(clean)) {
  if (/^(CI|NODE_.*|NAPI_.*|GATE_.*|FORCE_COLOR|NO_COLOR|COLORTERM|TERM|GITHUB_.*|BABEL_.*|BROWSERSLIST.*|ROLLDOWN_.*|ROLLUP_.*|DEBUG|LOG_LEVEL)$/.test(key)) delete clean[key];
}

function run(command, args, { cwd = work, env = {}, tapeFile, record = false, report }) {
  return new Promise((done) => {
    const at = process.hrtime.bigint();
    const child = spawn(command[0], [...command.slice(1), ...args], {
      cwd, stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...clean, ...(opt.native ? {} : { NAPI_RS_NATIVE_LIBRARY_PATH: tape, GATE_TAPE: tapeFile, ...(record ? { GATE_NATIVE: library } : {}), ...(report ? { GATE_REPORT: report } : {}) }), ...env },
    });
    const text = { stdout: '', stderr: '' };
    for (const s of ['stdout', 'stderr']) {
      child[s].setEncoding('utf8');
      child[s].on('data', (d) => { text[s] += d; });
    }
    let late = false;
    const timer = setTimeout(() => {
      late = true;
      child.kill('SIGKILL');
    }, limit);
    child.on('error', (e) => { text.stderr += e.message; });
    child.on('close', (status, signal) => {
      clearTimeout(timer);
      done({ status, signal, late, ...text, ms: Number(process.hrtime.bigint() - at) / 1e6 });
    });
  });
}

const node = [process.execPath];
const PAIR = { T0: ['node --jitless', '--jitless'], T1: ['node with Sparkplug', '--no-maglev', '--no-turbofan'] };
const engines = {};
for (const mode of modes) {
  if (!opt['no-pair']) engines[PAIR[mode][0]] = [process.execPath, ...PAIR[mode].slice(1)];
  engines[mode] = [...(ep9.endsWith('.mjs') ? [process.execPath, ep9] : [ep9]), 'run', ...MODES[mode]];
}

// What the replay says about the tape: the calls and answers that were not those of node. `node` is the
// report that node made in the same test: no file when the program does not load the library. `equal`: the
// program did all that node did; then it had the library, and a report that is missing is a fault too.
function tapeReport(file, node, equal) {
  if (opt.native) return { told: [] };
  const r = existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')) : undefined;
  if (r === undefined && !(node && existsSync(node))) return { told: [] };
  if (r === undefined && !equal) return { told: ['the library was not loaded'], kind: 'no library' };
  if (!r?.ended) return { told: [], missing: true };
  return {
    kind: 'calls',
    told: [
      ...r.differs.map((d) => `${d.what}: node ${d.node}; here ${d.here}`),
      ...(r.left > 0 ? [`${r.left} calls and answers of node did not come, the first: ${r.missing[0]}`] : []),
    ],
    stalled: r.stalled,
    idle: r.idle,
  };
}

// How a program died, if it did not end by itself. (Windows: a status above 2^31 is an exception.)
function death({ status, signal, late, stderr }, { stalled, missing }) {
  if (late) return `the time is over (${opt.minutes} minutes)`;
  if (stalled) return 'waited 30 s for the next call of the tape';
  if (signal) return `killed by ${signal}`;
  if (status >= 0x80000000) return `status 0x${status.toString(16)}`;
  if (/\bpanicked at\b/.test(stderr)) return 'a panic';
  return missing ? 'no report of the calls: the exit handlers did not run' : undefined;
}

// The kind of a difference of a step. It is on the list, so that a step that is known to give another value
// does not hide one that gives an error.
function kindOf(want, got) {
  if (got === undefined) return 'missing';
  const [a, b] = [want, got].map((s) => s.startsWith('throws '));
  return a === b ? 'value' : b ? 'error' : 'no error';
}

// Times, and the frames below an error, are not compared.
const plain = (s) => s.replace(/\d+(\.\d+)? ?(ms|s|μs|ns)\b/g, '<time>').replace(/\n +at [^\n]*/g, '').replaceAll('\r\n', '\n');

// The steps whose answer in node is an error (throws.txt), checked in the tests that run.
const throwing = readFileSync(opt.throws, 'utf8').split(/\r?\n/).filter((l) => l !== '' && !l.startsWith('#'));
function checkThrows(test, threw, ran) {
  const now = threw.map((step) => `${test.name}: ${step}`);
  const said = throwing.filter((l) => l.startsWith(`${test.name}: `) && (!ran || ran.includes(l.slice(test.name.length + 2))));
  const more = now.filter((l) => !said.includes(l));
  const less = said.filter((l) => !now.includes(l));
  if (more.length > 0) stop(`these steps are errors in node, and throws.txt does not say so (is a package missing?):\n${more.join('\n')}`);
  if (less.length > 0) stop(`these steps of throws.txt are no errors in node:\n${less.join('\n')}`);
}

// ---- the tests ----

// The lines `<step> => <JSON>` of a program, by step. The second step of one name is `<step> (2)`.
function steps(stdout) {
  const map = new Map();
  for (const line of stdout.split(/\r?\n/)) {
    if (line === '') continue;
    const at = line.indexOf(' => ');
    const name = at < 0 ? line : line.slice(0, at);
    let key = name;
    for (let i = 2; map.has(key); i++) key = `${name} (${i})`;
    map.set(key, at < 0 ? '' : line.slice(at + 4));
  }
  return map;
}

async function programTest(test) {
  const file = join(work, test.name.replace(/[^a-z0-9]+/gi, '-'));
  const args = [test.program, ...(test.args ?? [])];
  const reference = await run(node, args, { tapeFile: `${file}.tape`, record: true });
  if (reference.status !== 0) stop(`${test.name}: node with the library ends with ${reference.status}\n${reference.stderr}`);
  const want = steps(reference.stdout);
  checkThrows(test, [...want].filter(([, v]) => v.startsWith('throws ')).map(([k]) => k));
  const again = await run(node, args, { tapeFile: `${file}.tape`, report: `${file}.node.json` });
  const wrong = tapeReport(`${file}.node.json`).told;
  if (again.stdout !== reference.stdout || again.status !== 0 || wrong.length > 0) {
    const b = steps(again.stdout);
    const first = [...want].find(([k, v]) => b.get(k) !== v);
    stop(`${test.name}: ${UNEVEN}: ${wrong[0] ?? ''}\n${first?.[0]}\n  library ${first?.[1].slice(0, 500)}\n  tape    ${b.get(first?.[0])?.slice(0, 500)}`);
  }
  const result = { name: test.name, package: test.package, steps: want.size, node: again.ms, engines: {} };
  for (const [engine, command] of Object.entries(engines)) {
    const got = await run(command, args, { tapeFile: `${file}.tape`, report: `${file}.${engine}.json` });
    const lines = steps(got.stdout);
    const differ = [...want].filter(([k, v]) => lines.get(k) !== v).map(([k, v]) => ({ step: k, kind: kindOf(v, lines.get(k)), want: v, got: lines.get(k) }));
    const more = [...lines.keys()].filter((k) => !want.has(k));
    if (more.length > 0) differ.push({ step: '(more)', kind: 'text', want: 'no other line', got: more.join('\n').slice(0, 1500) });
    // (the steps that both sides print, in the order of each side)
    const both = [want, lines].map((side) => [...side.keys()].filter((k) => want.has(k) && lines.has(k)));
    const at = both[0].findIndex((k, i) => k !== both[1][i]);
    if (at >= 0) differ.push({ step: '(order)', kind: 'text', want: both[0][at], got: both[1][at] });
    const [err, wantErr] = [plain(got.stderr), plain(reference.stderr)];
    if (got.status !== 0) differ.push({ step: '(end)', kind: `status ${got.status}`, want: 'status 0', got: `status ${got.status}: ${err.trim().slice(0, 1500)}` });
    else if (err !== wantErr) differ.push({ step: '(stderr)', kind: 'text', want: wantErr, got: err });
    const tape = tapeReport(`${file}.${engine}.json`, `${file}.node.json`, differ.length === 0);
    if (tape.told.length > 0) differ.push({ step: '(tape)', kind: tape.kind, want: 'the calls of node', got: tape.told.join('\n').slice(0, 3000) });
    const died = death(got, tape);
    if (died) differ.push({ step: '(crash)', kind: 'crash', want: 'an end by itself', got: `${died}\n${got.stderr.trim().slice(0, 1500)}`, never: true });
    result.engines[engine] = { ms: got.ms, differ };
  }
  return result;
}

// ---- the command line ----

const CONFIG = 'input: "src/main.js", output: { dir: "dist" }, logLevel: "warn"';
const CLI_FILES = {
  'package.json': '{ "type": "module" }',
  'src/main.js': 'import { b } from "./b.ts"; console.log(b);',
  'src/b.ts': 'export const b: number = 1;',
  'src/bad.js': 'let a = ;',
  'plain.js': `export default { ${CONFIG} };`,
  'esm.mjs': `import { defineConfig } from "rolldown"; export default defineConfig({ ${CONFIG} });`,
  'common.cjs': `const path = require("node:path"); module.exports = { ${CONFIG}, cwd: path.resolve(__dirname) };`,
  'function.mjs': `export default (args) => { console.log("args", JSON.stringify(args)); return { ${CONFIG} }; };`,
  'async.mjs': `export default async () => ({ ${CONFIG} });`,
  'promise.mjs': `export default Promise.resolve({ ${CONFIG} });`,
  'array.mjs': `export default [{ ${CONFIG} }, { ${CONFIG.replace('dist', 'dist2')}, plugins: [{ name: "p", renderChunk(c) { return c + "//x"; } }] }];`,
  'types.ts': `import type { RolldownOptions } from "rolldown"; const c: RolldownOptions = { ${CONFIG} }; console.log(__filename.length > 0, import.meta.url.slice(-8)); export default c;`,
  'module.mts': `import { helper } from "./helper.ts"; export default helper<{ input: string }>({ ${CONFIG} });`,
  'helper.ts': 'export function helper<T>(c: T): T { return c; }',
  'throws.mjs': 'throw new TypeError("from the config");',
  'syntax.mjs': 'export default {;',
  'empty.mjs': 'export const a = 1;',
  'unknown.mjs': `export default { ${CONFIG}, nope: 1, output: { nope: 2, format: "es" } };`,
};
const CLI = {
  '--version': ['--version'],
  '-v': ['-v'],
  '--help': ['--help'],
  '--help in colors': { args: ['--help'], env: { FORCE_COLOR: '1' } },
  'no argument': [],
  'an unknown option': ['src/main.js', '--nope', '1', '-d', 'dist'],
  'a build': ['src/main.js', '-d', 'dist'],
  'a build to a file': ['src/main.js', '-o', 'dist/x.cjs', '-f', 'cjs', '-m', '-s', '--no-treeshake'],
  'a build to stdout': ['src/main.js'],
  'many options': ['src/main.js', '-d', 'dist', '--format', 'iife', '--name', 'N', '--globals', 'a:A,b:B', '-e', 'a,b', '--define', 'x:1', '--moduleTypes', '.png:dataurl', '--entry-file-names', '[name].js', '--environment', 'A:1,B'],
  'a bad value': ['src/main.js', '--format', 'nope'],
  'no such input': ['src/none.js', '-d', 'dist'],
  'a syntax error': ['src/bad.js', '-d', 'dist'],
  silent: ['src/main.js', '-d', 'dist', '--log-level', 'silent'],
  'no config there': ['-c'],
  'no such config': ['-c', 'none.mjs'],
  'a kind that is no config': ['-c', 'package.json'],
  ...Object.fromEntries(['plain.js', 'esm.mjs', 'common.cjs', 'function.mjs', 'async.mjs', 'promise.mjs', 'array.mjs', 'types.ts', 'module.mts', 'throws.mjs', 'syntax.mjs', 'empty.mjs', 'unknown.mjs']
    .map((f) => [`config ${f}`, ['-c', f, ...(f === 'function.mjs' ? ['--customArg', '1'] : [])]])),
  'native config plain.js': ['-c', 'plain.js', '--configLoader', 'native'],
  'native config module.mts': ['-c', 'module.mts', '--configLoader', 'native'],
};

async function cliTest(test) {
  const cwd = join(work, 'cli');
  for (const [f, code] of Object.entries(CLI_FILES)) {
    mkdirSync(dirname(join(cwd, f)), { recursive: true });
    writeFileSync(join(cwd, f), code);
  }
  const chosen = only.length === 0 || only.some((o) => test.name.includes(o)) ? Object.keys(CLI) : Object.keys(CLI).filter((name) => only.includes(`cli: ${name}`));
  if (chosen.length === 0) stop(`cli has no command line of the name in ${opt.only}`);
  const result = { name: test.name, package: test.package, steps: chosen.length, node: 0, engines: {} };
  for (const e of Object.keys(engines)) result.engines[e] = { ms: 0, differ: [] };
  const line = (r) => JSON.stringify({ status: r.status, stdout: plain(r.stdout), stderr: plain(r.stderr) });
  const errors = []; // the command lines that end with another status than 0 in node
  for (const name of chosen) {
    const given = CLI[name];
    const { args, env } = Array.isArray(given) ? { args: given } : given;
    const file = join(work, `cli-${name.replace(/[^a-z0-9]+/gi, '-')}`);
    const command = [join(work, 'node_modules', 'rolldown', 'bin', 'cli.mjs'), ...args];
    const common = { cwd, env, tapeFile: `${file}.tape` };
    const first = await run(node, command, { ...common, record: true });
    if (first.status !== 0) errors.push(name);
    const reference = line(first);
    const again = await run(node, command, { ...common, report: `${file}.node.json` });
    const wrong = tapeReport(`${file}.node.json`).told;
    if (line(again) !== reference || wrong.length > 0) stop(`cli ${name}: ${UNEVEN}: ${wrong[0] ?? ''}\n  library ${reference.slice(0, 1500)}\n  tape    ${line(again).slice(0, 1500)}`);
    result.node += again.ms;
    for (const engine of Object.keys(result.engines)) {
      const got = await run(engines[engine], command, { ...common, report: `${file}.${engine}.json` });
      const equal = line(got) === reference;
      const tape = tapeReport(`${file}.${engine}.json`, `${file}.node.json`, equal);
      const { told } = tape;
      let kind = got.status !== first.status ? `status ${got.status}` : equal ? tape.kind : 'text';
      // A command ends when its work is done; a timer that keeps it alive makes it end late. (The time after
      // the last call of the library; without the library the time over that of node.)
      if ((tape.idle ?? got.ms - again.ms) > 5_000) {
        if (equal && told.length === 0) kind = 'late';
        told.push('it ends more than 5 s late');
      }
      result.engines[engine].ms += got.ms;
      const died = death(got, tape);
      if (died) result.engines[engine].differ.push({ step: name, kind: 'crash', want: reference, got: `${died}\n${got.stderr.trim().slice(0, 1500)}`, never: true });
      else if (!equal || told.length > 0) result.engines[engine].differ.push({ step: name, kind, want: reference, got: `${line(got)} ${told.join('\n').slice(0, 1500)}` });
    }
  }
  checkThrows(test, errors, chosen);
  return result;
}

// ---- the run ----

// The steps that differ. These are no steps of the program, but they are on the list like one: its other
// lines, their order, its end, its stderr and its calls of the library.
const PARTS = ['(more)', '(order)', '(end)', '(stderr)', '(tape)', '(crash)'];
const failed = (r, mode) => r.engines[mode].differ.filter((d) => !PARTS.includes(d.step)).length;
const ended = (r, mode) => !r.engines[mode].differ.some((d) => PARTS.includes(d.step));

const results = new Array(tests.length);
let next = 0;
const jobs = Math.min(Number(opt.jobs), availableParallelism());
await Promise.all(Array.from({ length: jobs }, async () => {
  while (next < tests.length) {
    const i = next++;
    const r = results[i] = await (tests[i].cli ? cliTest : programTest)(tests[i]);
    const says = modes.map((e) => `${e} ${r.steps - failed(r, e)} of ${r.steps}${ended(r, e) ? '' : ' (not to its end)'}`);
    console.log(`${r.name}: ${says.join(', ')} steps equal`);
  }
}));

// The table: one line for each package.
const ms = (list, engine) => list.reduce((sum, r) => sum + (engine === 'node' ? r.node : r.engines[engine]?.ms ?? 0), 0);
for (const mode of modes) {
  console.log(`\n${mode} on ${system}\n| package | loads | hooks, builds, cli: equal steps | ms: ep9, ${PAIR[mode][0]}, node | ep9 / ${PAIR[mode][0]} |\n|---|---|---|---|---|`);
  for (const name of new Set(results.map((r) => r.package))) {
    const mine = results.filter((r) => r.package === name);
    const loads = mine.filter((r) => r.name.startsWith('load '));
    const rest = mine.filter((r) => !r.name.startsWith('load '));
    const good = (list) => {
      const all = list.reduce((n, r) => n + r.steps, 0);
      return all === 0 ? '-' : `${all - list.reduce((n, r) => n + failed(r, mode), 0)} of ${all}`;
    };
    // (the time of a program that does not run to its end says nothing)
    const whole = mine.every((r) => failed(r, mode) === 0 && ended(r, mode));
    const [a, b, c] = [mode, PAIR[mode][0], 'node'].map((e) => ms(mine, e));
    console.log(`| ${name} | ${good(loads)} | ${good(rest)} | ${a.toFixed(0)}, ${b ? b.toFixed(0) : '-'}, ${c.toFixed(0)} | ${b && whole ? (a / b).toFixed(2) : '-'} |`);
  }
}

// The list of known failures. A key is `<test>: <step>`; `T1 <test>: <step>` when T0 and T1 ran and do not
// differ in the same way; `<test>: *` when no step at all is equal, and T0 and T1 fail in the same way
// (not for cli: each of its steps is a program).
const now = new Map();
const equal = new Set(tests.filter((t) => t.cli).map((t) => t.name)); // the tests in which some step is equal, and cli
for (const r of results) {
  if (modes.some((m) => failed(r, m) < r.steps)) equal.add(r.name);
  const found = new Map(); // step -> mode -> the difference
  for (const mode of modes) {
    for (const d of r.engines[mode].differ) (found.get(d.step) ?? found.set(d.step, new Map()).get(d.step)).set(mode, d);
  }
  for (const [step, by] of found) {
    const all = [...by.values()];
    if (by.size === modes.length && all.every((d) => d.got === all[0].got)) now.set(`${r.name}: ${step}`, { ...all[0], mode: modes.join(', ') });
    else for (const [mode, d] of by) now.set(modes.length > 1 ? `${mode} ${r.name}: ${step}` : `${r.name}: ${step}`, { ...d, mode });
  }
}
if (opt.out) {
  mkdirSync(dirname(resolve(opt.out)), { recursive: true });
  writeFileSync(opt.out, `${JSON.stringify({ tool: 'tools/rolldown-gate/run.mjs', form: 3, target: system, node: NODE, modes, results }, null, 1)}\n`);
}
const HEAD = `# The steps of tools/rolldown-gate/run.mjs that give another result in ep9 than in node 24.22.1.
#   <test>: <step> [<kind>]  # <reason>            on every system, in T0 and T1, and in both the same result
#   <test>: *  # <reason>                          no step of this program is equal (it does not start); not for cli
#   T1 <test>: <step> [<kind>]  # <reason>         in T1 only, or in T1 with another result than in T0 (also T0)
#   <system> <test>: <step> [<kind>]  # <reason>   on one system (linux-x64, linux-arm64, macos-arm64, windows-x64)
# The kind of the difference: value (another one), error (node gives a value), no error (node gives an
# error), missing (no such line), status <n> (of the end), text (stdout or stderr), calls (of Rolldown's
# library), no library (it was not loaded), late (the command ends more than 5 s late).
# Parts that are no steps: (end) = the program ends with another status, (tape) = the calls of the library,
# (more) = lines that node does not print, (order) = the steps come in another order, (stderr) = its text.
# The reason says what is missing. A crash, a program that does not end and a missing report of the calls
# are never known. This list may only get shorter: a line whose step is equal now is a warning, and an error
# with --strict (CI: a push). --write-known takes such lines out; when a program with a * starts, it writes
# the steps of the program.
`;
const known = new Map(); // key -> { kind, reason, on: the system or '' }
const others = []; // the lines of other systems, and of a mode that did not run
const systems = ['linux-x64', 'linux-arm64', 'macos-arm64', 'windows-x64'];
for (const line of existsSync(opt.known) ? readFileSync(opt.known, 'utf8').split(/\r?\n/) : []) {
  if (line === '' || line.startsWith('#')) continue;
  const at = line.lastIndexOf('  # ');
  const reason = at < 0 ? '?' : line.slice(at + 4);
  if (reason.startsWith('?') && !opt['write-known']) stop(`${opt.known}: a line has no reason: ${line}`);
  const on = systems.find((s) => line.startsWith(`${s} `)) ?? '';
  let key = (at < 0 ? line : line.slice(0, at)).slice(on && on.length + 1);
  const mode = Object.keys(MODES).find((m) => key.startsWith(`${m} `));
  if ((on && on !== system) || (mode && !modes.includes(mode))) {
    others.push(line);
    continue;
  }
  if (mode && modes.length === 1) key = key.slice(mode.length + 1);
  const kind = key.match(/ \[([^[\]]+)\]$/)?.[1];
  if (kind) key = key.slice(0, -kind.length - 3);
  else if (!key.endsWith(': *') && !opt['write-known']) stop(`${opt.known}: a line has no kind: ${line}`);
  known.set(key, { kind, reason, on });
}
// The parts of a key: the test, and whether it holds for one mode only.
function parts(key) {
  const mode = modes.length > 1 ? modes.find((m) => key.startsWith(`${m} `)) : undefined;
  const rest = mode ? key.slice(mode.length + 1) : key;
  return { mode, rest, test: tests.find((t) => rest.startsWith(`${t.name}: `))?.name };
}
const whole = (k) => `${parts(k).test}: *`;
// A line with a * stands for a program that fails in the same way in every mode, and for no crash.
const isKnown = ([k, d]) => !d.never && (known.get(k)?.kind === d.kind || (parts(k).mode === undefined && parts(k).test !== 'cli' && known.has(whole(k))));
const isPassed = (k) => {
  const { mode, rest, test } = parts(k);
  if (test === undefined) return only.length === 0;
  if (rest.endsWith(': *')) return equal.has(test);
  return !now.has(k) && (mode ? !now.has(rest) : modes.every((m) => !now.has(`${m} ${k}`)));
};
const added = [...now].filter((e) => !isKnown(e));
if (opt['write-known']) {
  const never = [...now].filter(([, d]) => d.never).map(([k, d]) => `${k}: ${d.got}`);
  if (never.length > 0) stop(`a crash or a program that does not end cannot be on the list:\n${never.join('\n')}`);
  const keys = new Set([...now.keys()].map((k) => (parts(k).mode || equal.has(parts(k).test) ? k : whole(k))));
  const lines = [...keys].map((k) => {
    const { reason, on } = known.get(k) ?? known.get(parts(k).rest) ?? known.get(whole(k)) ?? { reason: '?', on: '' };
    return `${on && `${on} `}${k}${k.endsWith(': *') ? '' : ` [${now.get(k).kind}]`}  # ${reason}`;
  });
  writeFileSync(opt.known, `${HEAD}${[...lines, ...others].map((l) => `${l}\n`).join('')}`);
  console.log(`${lines.length} lines in ${opt.known}`);
  process.exit(0);
}
const passed = [...known.keys()].filter(isPassed);
const cut = (s, other) => {
  if (s === undefined) return '(no such line)';
  let i = 0;
  while (other !== undefined && i < s.length && s[i] === other[i]) i++;
  return `${i > 80 ? '..' : ''}${s.slice(Math.max(0, i - 80), i + 400)}`;
};
const told = new Set(); // the programs with no equal step: one text for each, the one of its end if there is one
for (const [k, d] of added) {
  const { mode, test } = parts(k);
  const start = !equal.has(test) && !d.never;
  const all = `${mode ? `${mode} ` : ''}${test}: `;
  if (start && told.has(all)) continue;
  if (start) told.add(all);
  const e = start ? now.get(`${all}(end)`) ?? d : d;
  const said = known.get(k)?.kind;
  console.log(`\n${d.never ? 'A CRASH OR NO END' : 'NEW DIFFERENCE'} (${e.mode}) ${start ? `${all}*` : `${k}${d.never ? '' : ` [${d.kind}]`}`}${said && !d.never ? `, on the list as [${said}]` : ''}\n  node ${cut(e.want, e.got)}\n  ep9  ${cut(e.got, e.want)}`);
}
for (const k of passed) console.log(`\n${k.endsWith(': *') ? 'THE PROGRAM STARTS NOW' : 'EQUAL NOW (or no step at all)'}: ${k}`);
if (passed.length > 0) {
  const text = `${passed.length} lines of ${opt.known} are too much: node tools/rolldown-gate/run.mjs --ep9 <ep9> --mode T0,T1 --write-known makes the list shorter`;
  console.log(`\n${process.env.GITHUB_ACTIONS && !opt.strict ? '::warning::' : ''}${text}`);
}
console.log(`\nrolldown-gate: ${added.length} new differences, ${now.size - added.length} known, ${passed.length} known lines that are equal now`);
process.exitCode = added.length > 0 || (opt.strict && passed.length > 0) ? 1 : 0;
