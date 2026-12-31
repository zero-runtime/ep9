// node --test tools/node-bench/node-bench.test.mjs: the runner and the table on planted programs. The engines are node with
// a file loaded before the program, so the test needs no ep9 and no checkout of node. About 30 seconds.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { median } from '../bench/lib/stats.mjs';
import { LEAST, MODULES, NOT_MEASURED, knobOf, rowName, spread } from './configs.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const tmp = mkdtempSync(path.join(os.tmpdir(), 'node-bench-test-'));
after(() => rmSync(tmp, { recursive: true, force: true }));
const src = path.join(tmp, 'src');
cpSync(path.join(HERE, 'testdata/src'), src, { recursive: true });
const posix = process.platform !== 'win32';                   // the wrappers of the engines are sh scripts

const engine = (name, file = name) => ['--engine', `${name}=${process.execPath} --require ${path.join(HERE, 'testdata', `${file}.cjs`)}`];
const runWith = (engines, out, ...rest) => spawnSync(process.execPath, [path.join(HERE, 'run.mjs'), '--src', src, '--out', path.join(tmp, out), ...engines,
                                                           '--target', '60', '--rounds', '3', '--maxrounds', '3', '--commit', '0123456789abcdef', ...rest], { encoding: 'utf8', env: { ...process.env, PLANTED_LOG: path.join(tmp, 'log.txt') } });
const run = (...a) => runWith([...engine('t0'), ...engine('jitless')], ...a);
const write = (out, j) => { const f = path.join(tmp, out); writeFileSync(f, JSON.stringify(j)); return f; };
const read = (out) => JSON.parse(readFileSync(path.join(tmp, out), 'utf8'));
const table = (...a) => spawnSync(process.execPath, [path.join(HERE, 'table.mjs'), ...a], { encoding: 'utf8' });

test('a slow row, a failure, a flag and a setup', { skip: !posix }, () => {
  const r = run('rows.json', '--', 'planted');
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const j = read('rows.json');
  const row = (n) => j.rows.find((x) => x.name.startsWith(`planted/${n}.js`));
  assert.equal(j.rows.length, 15);
  assert.deepEqual(j.expected, j.rows.map((x) => x.name));
  for (const x of j.rows) for (const p of Object.values(x.pairs)) assert.deepEqual([p.rounds.length, p.ratio], [3, median(p.rounds)]);
  assert.match(row('late').why.t0, /exit 3/);
  assert.match(row('second').why.t0, /not a second time/);
  assert.deepEqual(row('second').pairs, {});
  // The two programs that stop at an amount of work that the runner chose: node's own amount decides, for both engines.
  for (const x of j.rows.filter((y) => y.file.startsWith('planted/limit'))) {
    assert.deepEqual(x.why, {}, x.name);
    assert.ok(x.pairs['t0/jitless'].ratio > 0, x.name);
  }
  assert.equal(row('limit').work['t0+jitless'], 'n=500');
  assert.match(row('limit').back.t0, /^n=\d+: .*too many open files/);
  // The same amount of work again is no other question: a second try that passes does not take the failure away.
  assert.match(row('once').why.t0, /only the first time/);
  assert.deepEqual(row('once').pairs, {});
  assert.equal(j.commit, '0123456789abcdef');

  for (const x of j.rows.filter((y) => y.file === 'planted/slow.js')) {
    assert.ok(x.pairs['t0/jitless'].ratio < 0.5, JSON.stringify(x));
    assert.equal(x.pairs['t0/jitless'].word, 'below');
    assert.equal(x.pairs['t0/jitless'].rounds.length, 3);
    assert.ok(x.pairs['t0/jitless'].cpu < 0.5, 'the work is CPU time');
  }
  const fast = row('fast');
  assert.ok(fast.pairs['t0/jitless'].ratio > 2, JSON.stringify(fast));
  assert.equal(fast.pairs['t0/jitless'].word, 'ok');
  assert.equal(fast.pairs['t0/jitless'].short, true, 'under 20 ms in the faster engine');
  assert.ok(Number(fast.work['t0+jitless'].slice(2)) !== 5e6, 'the filter of the program does not hold the amount of work');

  const twice = row('twice').pairs['t0/jitless'];
  assert.ok(twice.ratio > 1.5 && twice.word === 'ok' && !twice.short, JSON.stringify(twice));

  assert.match(row('fail').why.t0, /structuredClone is not defined/);
  assert.equal(row('fail').why.jitless, undefined);
  assert.deepEqual(row('fail').pairs, {});
  assert.equal(row('silent').why.t0, 'it ended with no result');
  assert.deepEqual(row('setup').why, {});
  assert.ok(row('setup').pairs['t0/jitless'].ratio > 0);
  assert.ok(row('flag-not-needed').pairs['t0/jitless'].ratio > 0);

  assert.ok(row('flag-part').pairs['t0/jitless'].ratio > 0);
  const out = Object.fromEntries(j.left.map((l) => [l.name ?? l.file, l.why]));
  assert.deepEqual(Object.keys(out).sort(), ['planted/flag-part.js api=iter', 'planted/flag.js', 'planted/mode.js']);
  assert.match(out['planted/flag.js'], /needs --expose-internals \(.*internal\/util/);
  assert.match(out['planted/flag-part.js api=iter'], /needs --expose-internals \(.*internal\/util/);
  assert.equal(out['planted/mode.js'], 'its flags are a part of what it measures: --permission --allow-fs-read=*');
  assert.match(r.stdout, /planted\/fail\.js \| t0\/jitless FAIL/);
  assert.match(r.stdout, /SUMMARY rows 15, measured 10, with a failure 5, left out 3/);

  const below = path.join(tmp, 'below.json');
  const t = table('--below', below, path.join(tmp, 'rows.json'));
  assert.equal(t.status, 0, t.stderr);
  // The other rows do the same work in both engines, so noise puts some of them below 1.00.
  const lows = t.stdout.split('\n## ').find((s) => s.startsWith('Rows below 1.00, t0/jitless: '));
  for (const text of ['[1,2,3]', '{"a":1}']) assert.match(lows.split('\n').find((l) => l.startsWith(`| planted/slow.js text=${text} | `)), /\| \*\*0\.\d\d\*\*/);
  assert.doesNotMatch(lows, /planted\/fast\.js/);
  assert.match(t.stdout, /## FAIL in ep9: 5 rows/);
  assert.match(t.stdout, /\| planted \| 15 \| 15 of 15 \|/);
  assert.match(t.stdout, /## Left out: 2 files, and 1 configurations of 1 files that have other rows/);
  assert.match(t.stdout, /- planted\/flag-part\.js, 1 configurations: needs --expose-internals .*: api=iter\n/);
  assert.match(t.stdout, /structuredClone is not defined \| 1: planted\/fail\.js \(T0 /);
  assert.match(t.stdout, /- planted\/flag\.js: needs --expose-internals/);
  const names = JSON.parse(readFileSync(below, 'utf8'));
  assert.ok(names.includes('planted/slow.js text=[1,2,3]') && !names.includes('planted/fast.js'));
});

test('the same work for both engines, in turn, and the direction turns around', { skip: !posix }, () => {
  const lines = readFileSync(path.join(tmp, 'log.txt'), 'utf8').trim().split('\n').slice(-6).map((l) => l.split(' '));
  assert.deepEqual(lines.map((l) => l[0]), ['t0', 'jitless', 'jitless', 't0', 't0', 'jitless']);
  assert.equal(new Set(lines.map((l) => l[1])).size, 1);
});

test('a second reading takes the rows by name, and the table puts the rounds together', { skip: !posix }, () => {
  const names = path.join(tmp, 'names.json');
  writeFileSync(names, JSON.stringify(['planted/slow.js text=[1,2,3]', 'planted/slow.js text=gone']));
  const r = run('again.json', '--rows', names, '--', 'planted');
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.deepEqual(read('again.json').rows.map((x) => x.name), ['planted/slow.js text=[1,2,3]']);
  assert.deepEqual(read('again.json').left.map((l) => l.file), ['planted/slow.js text=gone']);
  const other = { ...read('again.json'), date: 'another machine' };
  other.rows[0].pairs['t0/jitless'].rounds = [3, 3, 3, 3, 3];
  writeFileSync(path.join(tmp, 'other.json'), JSON.stringify(other));
  assert.match(table(path.join(tmp, 'again.json'), path.join(tmp, 'other.json')).stdout, /\| planted \| 1 \| 1 of 2 \| 3\.00 \/ 3\.00 \/ 0 \|/);
  // A row between 1.00 and 1.20 is read again too; a row that is clearly above is not.
  const below = path.join(tmp, 'below2.json');
  const near = (r) => { other.rows[0].pairs['t0/jitless'].rounds = Array(7).fill(r); writeFileSync(path.join(tmp, 'near.json'), JSON.stringify(other)); table('--below', below, path.join(tmp, 'near.json')); return JSON.parse(readFileSync(below, 'utf8')).length; };
  assert.deepEqual([near(0.9), near(1.1), near(1.3)], [1, 1, 0]);
  // Failures of node itself are counted by row, not by engine, and a row that no machine had time for is no failure of ep9.
  other.expected = [];
  other.rows = [{ name: 'planted/a.js', file: 'planted/slow.js', why: { t0: 'x', jitless: 'x', t1: 'x', sparkplug: 'x', node: 'x' }, engines: {}, pairs: {} },
                { name: 'planted/b.js', file: 'planted/slow.js', why: { all: 'no time' }, engines: {}, pairs: {} }];
  writeFileSync(path.join(tmp, 'why.json'), JSON.stringify(other));
  const w = table(path.join(tmp, 'why.json')).stdout;
  assert.match(w, /## FAIL in ep9: 0 rows/);
  assert.match(w, /## No reference: 1 rows where node itself fails/);
  assert.match(w, /## Not read: 1 rows\n\n- planted\/b\.js: no time/);
  // The same reading under two names (a glob and a path, a copy) counts once: no new median, no more rounds, no more machines.
  const once = table(path.join(tmp, 'again.json')).stdout;
  assert.match(once, /\| planted \| 1 \| 1 of 2 \| 0\.\d\d \/ 0\.\d\d \/ 1 \|/);
  copyFileSync(path.join(tmp, 'again.json'), path.join(tmp, 'copy.json'));
  const twice = table(path.join(tmp, 'again.json'), path.join(tmp, 'again.json'), path.join(tmp, 'copy.json'));
  assert.equal(twice.stdout, once);
  assert.match(twice.stderr, /copy\.json is the same reading as .*again\.json/);
});

test('a failure of ep9 on one machine stays when node fails on another one', () => {
  const j = (date, why) => write(`${date}.json`, { target: 'linux-x64', part: '0/1', date, commit: null, node: 'v1', cpu: 'c', rounds: 3, target_ms: 300, files: { 'planted/a.js': { picked: 1, of: 1 } }, left: [],
                                                   expected: ['planted/a.js'], rows: [{ name: 'planted/a.js', file: 'planted/a.js', why, engines: {}, pairs: {} }] });
  const files = [j('one', { t0: 'ep9 is wrong' }), j('two', { jitless: 'no memory', t0: 'no memory' })];
  for (const l of [files, files.toReversed()]) {
    const t = table(...l).stdout;
    assert.match(t, /## FAIL in ep9: 1 rows\n\n.*\n.*\n\| ep9 is wrong \| 1: planted\/a\.js \(T0 x64\) \|\n\n/);
    assert.match(t, /## No reference: 1 rows where node itself fails\n\n.*\n\n- planted\/a\.js \(jitless\): no memory\n/);
    assert.match(t, /\| planted \| 1 \| 1 of 1 \| - \| - \| - \| 1 \|/);
  }
});

test('a machine that stops leaves a whole file, and the table names the rows that it did not read', { skip: !posix }, async () => {
  const out = path.join(tmp, 'cut.json');
  const child = spawn(process.execPath, [path.join(HERE, 'run.mjs'), '--src', src, '--out', out, ...engine('t0'), ...engine('jitless'), '--target', '60', '--maxrounds', '3', '--', 'planted'],
                      { env: { ...process.env, TMPDIR: tmp }, stdio: ['ignore', 'pipe', 'inherit'] });
  const gone = new Promise((done) => { child.on('exit', done); });
  await new Promise((done) => { child.stdout.on('data', done); child.on('exit', done); });      // the first row
  child.kill('SIGKILL');
  await gone;
  const j = read('cut.json');
  assert.equal(j.expected.length, 15);
  assert.ok(j.rows.length < 15, `${j.rows.length} rows`);
  const missing = 15 - j.rows.length;
  const t = table(out);
  assert.match(t.stdout, new RegExp(`## Not read: ${missing} rows\n\n- planted/.*: the run stopped before this row\n`));
  assert.match(t.stderr, new RegExp(`cut\\.json is not finished: ${missing} of 15 rows are missing`));
  assert.doesNotMatch(table(out, path.join(tmp, 'rows.json')).stdout, /## Not read/, 'another machine read them');
});

test('plain node gets an amount of work of its own', { skip: !posix }, () => {
  const names = path.join(tmp, 'names-node.json');
  writeFileSync(names, JSON.stringify(['planted/slow.js text=[1,2,3]']));
  const r = runWith([...engine('t1', 't0'), ...engine('sparkplug', 't0'), ...engine('node', 'plain')], 'node.json', '--rows', names, '--', 'planted');
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const [x] = read('node.json').rows;
  assert.equal(x.pairs['t1/node'].rounds.length, 3);
  assert.ok(x.engines.node.ms > 60, `the slow engine alone would give node 2 ms, this is ${x.engines.node.ms}`);
  assert.ok(Number(x.work.node.slice(2)) > 5 * Number(x.work['t1+sparkplug+node'].slice(2)), JSON.stringify(x.work));
  assert.ok(x.pairs['t1/node'].ratio < 0.2 && !x.pairs['t1/node'].short, JSON.stringify(x.pairs));
});

test('--ep9 makes the five usual engines with their flags, from any folder', { skip: !posix }, () => {
  writeFileSync(path.join(tmp, 'ep9-stand-in'), `#!/bin/sh\n[ "$1" = run ] || exit 9\nshift\n[ "$1" != --tier=baseline ] || shift\nexec "${process.execPath}" "$@"\n`);
  chmodSync(path.join(tmp, 'ep9-stand-in'), 0o755);
  const names = path.join(tmp, 'names-five.json');
  writeFileSync(names, JSON.stringify(['planted/slow.js text=[1,2,3]']));
  const r = spawnSync(process.execPath, [path.join(HERE, 'run.mjs'), '--src', src, '--out', 'five.json', '--ep9', 'ep9-stand-in', '--rows', names, '--target', '30', '--maxrounds', '3', '--', 'planted'], { cwd: tmp, encoding: 'utf8' });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const j = read('five.json');
  assert.deepEqual(j.engines.map((e) => `${e.name} ${e.flags}`.trim()), ['t0 run', 'jitless --jitless', 't1 run --tier=baseline', 'sparkplug --no-maglev --no-turbofan', 'node']);
  assert.deepEqual(j.rows[0].why, {});
  assert.deepEqual(Object.keys(j.rows[0].pairs), ['t0/jitless', 't1/sparkplug', 't1/node']);
});

test('the name of a row does not hold the folder of the checkout', () => {
  const r = spawnSync(process.execPath, [path.join(HERE, 'run.mjs'), '--src', src, '--list', '--', 'named'], { encoding: 'utf8' });
  assert.equal(r.stdout.trim(), `named/where.js dir=${path.join('<node>', 'benchmark')} (1 of 1)`);
});

test('programs whose n is the data', () => {
  assert.equal(knobOf('util/inspect-array.js', { type: 'mixedArray', n: 5000, len: 100 }), null);
  assert.equal(rowName('util/inspect-array.js', { type: 'mixedArray', n: 5000 }), 'util/inspect-array.js type=mixedArray n=5000');
  assert.equal(knobOf('util/inspect-array.js', { type: 'denseArray', n: 5000, len: 100 }).key, 'n');
  assert.equal(knobOf('esm/require-esm.js', { n: 1000 }), null);
  // How many timers and ticks wait at the same time: two values are two rows.
  const timers = 'timers/timers-timeout-nexttick.js';
  assert.equal(spread(timers, [{ n: 5e4 }, { n: 5e6 }], 1).all, 2);
  assert.deepEqual([5e4, 5e6].map((n) => rowName(timers, { n })), [`${timers} n=50000`, `${timers} n=5000000`]);
  assert.equal(spread('process/next-tick-loop.js', [{ n: 1e4, loop: 100 }, { n: 2e4, loop: 100 }], 9).picked.length, 2);
});

test('a program that asks for a cache gets an amount of work that fills it', { skip: !posix }, () => {
  const file = 'vm/compile-script-in-isolate-cache.js';
  const r = run('cache.json', '--', file);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(read('cache.json').rows[0].work['t0+jitless'], `n=${LEAST[file]}`);
  assert.ok(LEAST[file] >= 20);
});

test('job.sh measures the commit that it built, or nothing', { skip: !posix }, () => {
  const bin = path.join(tmp, 'bin');
  const out = path.join(tmp, 'job');
  mkdirSync(path.join(tmp, 'target/release'), { recursive: true });
  mkdirSync(bin);
  const rev = readFileSync(path.join(HERE, '../../third_party/node-test.commit'), 'utf8').trim();
  const fake = (file, text) => { writeFileSync(file, `#!/bin/sh\n${text}\n`); chmodSync(file, 0o755); };
  fake(path.join(bin, 'node'), 'if [ "$1" = --version ]; then echo v24.22.1; else echo "RUN $@"; fi');
  fake(path.join(bin, 'git'), `[ "$1" != init ] || mkdir -p "$3/.git"\necho ${rev}`);
  const ep9 = path.join(tmp, 'target/release/ep9');
  const job = (cargo) => {
    fake(path.join(bin, 'cargo'), cargo);
    fake(ep9, 'echo an old ep9');
    return spawnSync('bash', [path.join(HERE, 'job.sh'), out, '--part', '0/2'], { encoding: 'utf8', env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, CARGO_BUILD_TARGET: 'some-triple', CARGO_TARGET_DIR: path.join(tmp, 'target'), NODE_BENCH_SRC: path.join(tmp, 'job-src') } });
  };
  const bad = job('echo "error: no"; exit 101');
  assert.equal(bad.status, 3, bad.stdout + bad.stderr);
  assert.match(bad.stderr, /the build failed; nothing is measured/);
  assert.doesNotMatch(bad.stdout, /RUN|old ep9/);
  // A build that puts its program in another folder leaves nothing to measure.
  const elsewhere = job('exit 0');
  assert.equal(elsewhere.status, 3, elsewhere.stdout + elsewhere.stderr);
  assert.match(elsewhere.stderr, /the build made no .*release\/ep9; nothing is measured/);
  assert.doesNotMatch(elsewhere.stdout, /RUN|old ep9/);
  const good = job(`[ -z "$CARGO_BUILD_TARGET" ] || exit 1\nprintf '#!/bin/sh\\necho a new ep9\\n' > '${ep9}'; chmod 755 '${ep9}'`);
  assert.equal(good.status, 0, good.stdout + good.stderr);
  assert.match(good.stdout, /a new ep9/);
  assert.match(good.stdout, new RegExp(`RUN \\S*run\\.mjs .*--commit ${rev} --part 0/2`));
});

test('sync.sh changes no folder that it did not make', { skip: !posix }, () => {
  const sync = (dir) => spawnSync('bash', [path.join(HERE, 'sync.sh'), dir], { encoding: 'utf8' });
  const git = (...a) => spawnSync('git', a, { encoding: 'utf8' });
  const mine = path.join(tmp, 'my-node');
  assert.equal(git('init', '-q', mine).status, 0);
  writeFileSync(path.join(mine, 'work.js'), 'not saved anywhere');
  const config = readFileSync(path.join(mine, '.git/config'), 'utf8');
  const plain = path.join(tmp, 'no-checkout');
  mkdirSync(plain);
  writeFileSync(path.join(plain, 'work.js'), 'not saved anywhere');
  for (const dir of [mine, plain]) {
    const r = sync(dir);
    assert.equal(r.status, 1, r.stdout + r.stderr);
    assert.match(r.stderr, /is not empty and sync\.sh did not make it; nothing is changed/);
    assert.equal(readFileSync(path.join(dir, 'work.js'), 'utf8'), 'not saved anywhere');
  }
  assert.equal(readFileSync(path.join(mine, '.git/config'), 'utf8'), config);
  assert.equal(existsSync(path.join(plain, '.git')), false);
});

test('an empty list is not a pass', () => {
  const empty = run('empty.json', '--', 'empty');
  assert.equal(empty.status, 1);
  assert.match(empty.stdout, /SUMMARY rows 0, measured 0/);
  const none = run('none.json', '--', 'filtered');
  assert.equal(none.status, 1);
  assert.match(read('none.json').left[0].why, /keeps none of its 2 configurations/);
  assert.equal(run('x.json', '--', 'no-such-module').status, 2);
  assert.equal(spawnSync(process.execPath, [path.join(HERE, 'run.mjs')]).status, 2);
});

test('the parts of a reading are the whole list, once each', () => {
  const list = (...a) => spawnSync(process.execPath, [path.join(HERE, 'run.mjs'), '--src', src, '--list', ...a, '--', 'planted'], { encoding: 'utf8' })
    .stdout.split('\n').filter((l) => l && !l.startsWith('LEFT OUT')).sort();
  const all = list();
  assert.equal(all.length, 15);
  assert.deepEqual([...list('--part', '0/3'), ...list('--part', '1/3'), ...list('--part', '2/3')].sort(), all);
});

test('the spread takes each value of each argument before it takes a second one', () => {
  const queue = [];
  for (const a of ['x', 'y', 'z']) for (const b of [1, 2, 3]) for (const n of [10, 1000]) queue.push({ a, b, n });
  const s = spread('any/file.js', queue, 3);
  assert.equal(s.all, 9, 'configurations that differ in the amount of work only are one');
  assert.deepEqual(new Set(s.picked.map((c) => c.a)), new Set(['x', 'y', 'z']));
  assert.deepEqual(new Set(s.picked.map((c) => c.b)), new Set([1, 2, 3]));
  assert.equal(spread('any/file.js', queue, 100).picked.length, 9);
  // n = 1 beside a larger n asks for the first call.
  assert.deepEqual(spread('any/file.js', [{ n: 1 }, { n: 5000 }], 9).picked, [{ n: 1 }, { n: 5000 }]);
  assert.equal(rowName('any/file.js', { a: 'x', n: 1 }), 'any/file.js a=x n=1');
  assert.equal(rowName('any/file.js', { a: 'x', n: 9 }), 'any/file.js a=x');
  assert.deepEqual(knobOf('any/file.js', { len: 4, dur: 5 }), { key: 'dur', kind: 'seconds' });
  assert.equal(knobOf('any/file.js', { len: 4 }), null);
});

test('no folder is in both lists', () => {
  assert.deepEqual(MODULES.filter((m) => NOT_MEASURED[m]), []);
});
