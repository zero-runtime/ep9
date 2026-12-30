// The gate of M4 exit 3 (docs/plan/07-runtime.md section 6; the pins: research 33, P3 and P4): the
// programs tsc and prettier, as npm gives them, run in ep9 with the output of node 24.22.1.
//
//   tsc 6.0.3      builds hono with its declarations: 376 files
//   prettier 3.10.2  formats the 100 files of prettier-100.txt of hono in place
//
//   copy of the inputs ─► node (the reference) ─► its files ─┐
//                      ─► node --jitless (its time only)     ├─► a compare byte by byte ─► the report
//                      ─► ep9, each mode ─► its files ───────┘
//
// usage: node tools/m4-tools/run.mjs --ep9 <ep9> [options]     (after scripts/sync-npm-pins.sh)
//   --ep9 <path>        the ep9 that is tested (its command is `ep9 run`)
//   --gate <list>       tsc,prettier (default: both)
//   --mode <list>       T0 (the default flags), T1 (--tier=baseline); default T0
//   --target <name>     linux-x64, linux-arm64, macos-arm64, windows-x64 (default: this machine)
//   --work <dir>        a folder that this script makes and empties (default target/m4-tools)
//   --out <file>        the report (JSON; the form "1" that `cargo xtask m4-exit --tools` reads)
//   --no-jitless        no run of node --jitless (node_jitless_ms is null)
//   --minutes <n>       the limit of one run (default 10)
//   --code-cache <dir>  the folder of the code cache of ep9 (default off: each run compiles, whatever ran before)
// The node that runs this script is the reference: it must be 24.22.1.
// Status: 0 = every run is equal to node, 1 = a run differs, 2 = usage or a missing input.
// Network: none.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const NODE = 'v24.22.1';
const LIST_SHA256 = '6b41f369a9f24efdd78e477f6ea75eae956573f46650f263f322d9b5a08050a6';
const MODES = { T0: [], T1: ['--tier=baseline'] };
// What a report is made of, when scripts/m4-exit-log.sh is not there to say it.
const PATHS = ('crates Cargo.toml Cargo.lock rust-toolchain.toml third_party/regress.commit ' +
  'third_party/patches/regress third_party/icu4x.commit third_party/patches/icu4x third_party/oxc.commit ' +
  'third_party/patches/oxc .cargo .github/workflows/ci.yml').split(' ');

function stop(message) {
  console.error(`m4-tools: ${message}`);
  process.exit(2);
}

function options() {
  const str = (value) => ({ type: 'string', default: value });
  let values;
  try {
    ({ values } = parseArgs({
      options: {
        ep9: { type: 'string' }, out: { type: 'string' }, gate: str('tsc,prettier'), mode: str('T0'),
        target: { type: 'string' }, work: str(join(root, 'target', 'm4-tools')), minutes: str('10'), 'code-cache': str('off'),
        'no-jitless': { type: 'boolean', default: false },
      },
    }));
  } catch (e) {
    stop(e.message);
  }
  if (!values.ep9) stop('--ep9 <path> is missing');
  const os = { linux: 'linux', darwin: 'macos', win32: 'windows' }[process.platform];
  return {
    ...values,
    ep9: resolve(values.ep9),
    work: resolve(values.work),
    gates: values.gate.split(','),
    modes: values.mode.split(','),
    target: values.target ?? `${os}-${process.arch}`,
    limit: Number(values.minutes) * 60_000,
    cache: values['code-cache'] === 'off' ? 'off' : resolve(values['code-cache']),
  };
}

const opt = options();
if (process.version !== NODE) stop(`node is ${process.version}, the reference is ${NODE}`);
if (!existsSync(opt.ep9)) stop(`there is no ${opt.ep9}`);
for (const gate of opt.gates) if (!['tsc', 'prettier'].includes(gate)) stop(`no gate ${gate}`);
for (const mode of opt.modes) if (!Object.hasOwn(MODES, mode)) stop(`no mode ${mode}`);

const git = (dir, ...args) => {
  const r = spawnSync('git', ['-C', dir, ...args], { encoding: 'utf8', maxBuffer: 1 << 26 });
  return r.status === 0 ? r.stdout.trim() : '';
};

// ---- the inputs ----

// A package that scripts/sync-npm-pins.sh unpacked: its folder and the hash of its tarball.
function pinned(name) {
  const line = readFileSync(join(root, 'third_party', 'npm-pins.txt'), 'utf8').split(/\r?\n/)
    .find((l) => l.startsWith(`${name} `)) ?? stop(`third_party/npm-pins.txt has no ${name}`);
  const [, version, integrity] = line.split(' ');
  const dir = join(root, 'third_party', 'npm', `${name.replace('@', '').replace('/', '-')}-${version}`);
  const stamp = join(dir, '.ep9-stamp');
  if (!existsSync(stamp) || readFileSync(stamp, 'utf8').trim() !== line) {
    stop(`${dir} is not the pin: run bash scripts/sync-npm-pins.sh`);
  }
  return { dir, integrity, package: `${name}@${version}` };
}

const hono = join(root, 'third_party', 'hint-hono');
const honoCommit = readFileSync(join(root, 'third_party', 'hint-hono.commit'), 'utf8').trim();
if (git(hono, 'rev-parse', 'HEAD') !== honoCommit || git(hono, 'status', '--porcelain', '--', ':!.ep9-stamp') !== '') {
  stop('third_party/hint-hono is not the pin: run bash scripts/sync-npm-pins.sh');
}

// Copies files of the hono checkout (paths from its root) to `to`.
function copyHono(paths, to) {
  for (const p of paths) {
    mkdirSync(dirname(join(to, p)), { recursive: true });
    cpSync(join(hono, p), join(to, p));
  }
}

// The files under `dir`, as sorted paths with `/`.
function filesOf(dir) {
  if (!existsSync(dir)) return [];
  return readdirSync(dir, { recursive: true, withFileTypes: true })
    .filter((e) => !e.isDirectory())
    .map((e) => join(e.parentPath, e.name).slice(dir.length + 1).replaceAll('\\', '/'))
    .sort();
}

// ---- the gates ----

// Each gate: `prepare` makes the input once; `args(out)` is the command line of one run, which writes
// its files into the folder `out`, from the folder `cwd(out)`.
const gates = {
  tsc: {
    ...(opt.gates.includes('tsc') ? pinned('typescript') : {}),
    input: `honojs/hono@${honoCommit}`,
    prepare(work) {
      copyHono(git(hono, 'ls-files').split('\n'), join(work, 'hono'));
      const types = join(work, 'types', 'node_modules');
      cpSync(pinned('@types/node').dir, join(types, '@types', 'node'), { recursive: true });
      cpSync(pinned('undici-types').dir, join(types, 'undici-types'), { recursive: true });
      const compilerOptions = {
        typeRoots: ['../types/node_modules/@types'],
        declaration: true, noEmit: false, composite: false, incremental: false,
      };
      writeFileSync(join(work, 'hono', 'tsconfig.pin.json'),
        JSON.stringify({ extends: './tsconfig.build.json', compilerOptions }));
    },
    cwd: (work) => join(work, 'hono'),
    args(work, out) {
      return [join(this.dir, 'lib', 'tsc.js'), '-p', 'tsconfig.pin.json', '--outDir', out];
    },
    stdout: (text) => text,
  },
  prettier: {
    ...(opt.gates.includes('prettier') ? pinned('prettier') : {}),
    input: `sha256 ${LIST_SHA256}`,
    prepare() {
      const list = readFileSync(join(root, 'tools', 'm4-tools', 'prettier-100.txt'), 'utf8').replaceAll('\r', '');
      const sha256 = createHash('sha256').update(list).digest('hex');
      if (sha256 !== LIST_SHA256) stop(`prettier-100.txt has the sha256 ${sha256}`);
      this.list = list.trim().split('\n');
    },
    cwd: (work, out) => out,
    args(work, out) {
      copyHono(this.list, out);
      return [join(this.dir, 'bin', 'prettier.cjs'), '--no-config', '--no-editorconfig', '--write', ...this.list];
    },
    // `README.md 40ms (unchanged)`: the time is not a part of the output.
    stdout: (text) => text.replace(/ \d+ms/g, ''),
  },
};

// One run: an engine (its command) on a gate, with the files in work/<gate>/<name>.
function run(gate, name, command) {
  const work = join(opt.work, gate);
  const out = join(work, name);
  mkdirSync(out, { recursive: true });
  const g = gates[gate];
  const args = [...command.slice(1), ...g.args(work, out)];
  const at = process.hrtime.bigint();
  // The variables of a CI change what the programs print (colors) or do.
  const env = { ...process.env, EP9_CODE_CACHE: opt.cache };
  for (const key of ['CI', 'NODE_OPTIONS', 'NODE_ENV', 'FORCE_COLOR', 'NO_COLOR', 'GITHUB_ACTIONS']) delete env[key];
  const r = spawnSync(command[0], args, {
    cwd: g.cwd(work, out), env, encoding: 'utf8', timeout: opt.limit, maxBuffer: 1 << 26,
  });
  const ms = Math.round(Number(process.hrtime.bigint() - at) / 1e6);
  console.log(`${gate} ${name}: status ${r.status}${r.signal ? ` (${r.signal})` : ''}, ${ms} ms`);
  return { out, ms, status: r.status, stdout: g.stdout(r.stdout ?? ''), stderr: r.stderr ?? '' };
}

// The compare of the files of `got` with those of the reference `want`.
function compare(want, got) {
  const a = filesOf(want.out);
  const b = new Set(filesOf(got.out));
  const missing = a.filter((f) => !b.has(f));
  const differ = a.filter((f) => b.has(f) && !readFileSync(join(want.out, f)).equals(readFileSync(join(got.out, f))));
  const known = new Set(a);
  const extra = [...b].filter((f) => !known.has(f));
  return {
    files: a.length,
    same: a.length - missing.length - differ.length,
    differ: differ.slice(0, 20),
    missing: missing.slice(0, 20),
    extra: extra.slice(0, 20),
  };
}

// ---- the report ----

const { stdout, stderr } = spawnSync(opt.ep9, ['--version'], { encoding: 'utf8' });
const version = `${stdout}\n${stderr}`;
const forks = spawnSync('bash', ['-c', '. scripts/sync-lib.sh; root=$PWD; fork_attest regress icu4x oxc'],
  { cwd: root, encoding: 'utf8' }).stdout ?? '';
const said = existsSync(join(root, 'scripts', 'm4-exit-log.sh')) ?
  spawnSync('bash', ['scripts/m4-exit-log.sh', '--paths'], { cwd: root, encoding: 'utf8' }).stdout.trim().split(/\s+/) :
  PATHS;
const report = {
  tool: 'tools/m4-tools/run.mjs',
  form: 1,
  target: opt.target,
  commit: git(root, 'rev-parse', 'HEAD'),
  dirty: git(root, 'status', '--porcelain', '--untracked-files=no') !== '',
  tree: Object.fromEntries(said.map((p) => [p, git(root, 'rev-parse', '--verify', '--quiet', `HEAD:${p}`)])
    .filter(([, id]) => id !== '')),
  forks: forks.trim(),
  engine: /^ep9 build: (.*)$/m.exec(version)?.[1].trim() ?? '',
  build: /^features .*$/m.exec(version)?.[0].trim() ?? '',
  node: process.version,
  runs: [],
};

// Only a folder that this script made is emptied.
const mark = join(opt.work, '.m4-tools');
if (existsSync(opt.work) && !existsSync(mark)) stop(`${opt.work} is there and not made by this script`);
rmSync(opt.work, { recursive: true, force: true });
mkdirSync(opt.work, { recursive: true });
writeFileSync(mark, '');
let bad = 0;
for (const gate of opt.gates) {
  const g = gates[gate];
  g.prepare(join(opt.work, gate));
  const node = run(gate, 'node', [process.execPath]);
  const jitless = opt['no-jitless'] ? { ms: null } : run(gate, 'node-jitless', [process.execPath, '--jitless']);
  for (const mode of opt.modes) {
    const flags = MODES[mode];
    const got = run(gate, `ep9-${mode}`, [opt.ep9, 'run', ...flags]);
    const row = {
      gate, mode, flags,
      package: g.package, integrity: g.integrity, input: g.input,
      shim: false,
      status: got.status,
      node_status: node.status,
      same_stdout: got.stdout === node.stdout,
      ...compare(node, got),
      ms: got.ms,
      node_jitless_ms: jitless.ms,
    };
    const ok = row.status === 0 && node.status === 0 && row.same_stdout && row.files > 0 &&
      row.same === row.files && row.extra.length === 0;
    if (!ok) {
      bad++;
      const why = got.stderr.trim().split('\n')[0];
      if (why) row.why = why.slice(0, 300);
    }
    report.runs.push(row);
    console.log(`${ok ? 'PASS' : 'FAIL'} ${gate} ${mode}: ${row.same} of ${row.files} files equal to node` +
      `${row.same_stdout ? '' : ', another stdout'}${row.extra.length ? `, ${row.extra.length} extra` : ''}` +
      `${row.why ? `, ${row.why}` : ''}; ${row.ms} ms (node ${node.ms}, node --jitless ${jitless.ms})`);
    for (const f of [...row.missing, ...row.differ].slice(0, 5)) console.log(`  ${f}`);
  }
}
if (opt.out) {
  mkdirSync(dirname(resolve(opt.out)), { recursive: true });
  writeFileSync(opt.out, `${JSON.stringify(report, null, 2)}\n`);
}
process.exitCode = bad === 0 ? 0 : 1;
