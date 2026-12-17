// ep9 code (R40 W4-0): the tests of the B0 runner and reader (b0-run.mjs) on made-up runs: the
// order (equal engines under a drift read 1.00), the cell form, cells end to end with a fake engine (testdata/fake-b0-engine.mjs: the
// expected text, REFUSED, FAILED by exit code, by --run-timeout and in a later round; the checks
// of every timed run: the text after the timed calls, bad, sink, iters; a later FAILED drops the
// samples), the summary arithmetic (us per call, intervals, paired ratios and their kinds,
// geomean, j_us) and the usage exits. No timing is read.
//   node --test tools/bench/http/b0.test.mjs
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { analyze, cellSchedule, cmdCells, DEFAULT_RATIOS, normalize, parseArgs, parseB0Line, parseCell, rotate, SCHEMA, sizeOfText, summarize, UsageError } from './b0-run.mjs';

const here = (f) => fileURLToPath(new URL(f, import.meta.url));
const FAKE = here('./testdata/fake-b0-engine.mjs');
const T = { timeout: 30_000 };
const tmp = () => mkdtempSync(path.join(tmpdir(), 'b0-test-'));
const fake = (name, mode, ...opts) => `${name}=${mode}:${process.execPath},${FAKE}${opts.map((o) => `,${o}`).join('')}`;

test('rotate and cellSchedule: the cases turn by one per round; the cells of a case run together, reversed in odd rounds', T, () => {
  assert.deepEqual(rotate([1, 2, 3], 1), [2, 3, 1]);
  assert.deepEqual(rotate([1, 2, 3], -1), [3, 1, 2]);
  assert.deepEqual(cellSchedule(['a', 'b'], ['K1', 'K2'], 2).map((x) => `${x.round}${x.unit.k}${x.unit.cell}`), ['0K1a', '0K1b', '0K2a', '0K2b', '1K2b', '1K2a', '1K1b', '1K1a']);
});

test('the order: equal engines under a drift read 1.00 with no side word (review finding 1)', T, () => {
  // The job's 5 cells (in its --cell order) and 5 cases, 31 rounds + 1 warm-up. Every cell is the
  // same engine, and its time per call falls by 0.2% with each run in the run order (the drift
  // model of the review). The old order (each cell's 5 cases in a block, turned by one per round)
  // read ep9rt-shim/node-jitless-shim 0.990 [0.990-0.990] "below" here.
  const cells = [['node', 'native'], ['node-jitless', 'native'], ['node-shim', 'shim'], ['node-jitless-shim', 'shim'], ['ep9rt-shim', 'shim']].map(([name, mode]) => ({ name, mode, argv: ['x'] }));
  const cases = ['HR1', 'HR2', 'HR3', 'HR4', 'HR5'];
  const order = cellSchedule(cells, cases, 32);
  assert.equal(order.length, 32 * 25);
  const samples = order.map((x, i) => ({ round: x.round, warmup: x.round < 1, cell: x.unit.cell.name, case: x.unit.k, iters: 1000, ns: 1e7 * 0.998 ** i }));
  const a = analyze({ cases, cells, samples });
  const slot = (r, cell, k) => order.findIndex((x) => x.round === r && x.unit.cell.name === cell && x.unit.k === k);
  for (const p of DEFAULT_RATIOS) {
    const [pa, pb] = p.split('/');
    for (const k of cases) {
      const v = a.ratio[p][k];
      assert.equal(v.side, 'marginal', `${p} ${k}: ${v.median} [${v.interval}] ${v.side}`);
      // Each cell of the pair leads in 15 or 16 of the 31 rounds, at the same distance.
      const gaps = [];
      for (let r = 1; r < 32; r++) gaps.push(slot(r, pa, k) - slot(r, pb, k));
      const after = gaps.filter((g) => g > 0).length;
      assert.ok(after === 15 || after === 16, `${p} ${k}: ${pa} after ${pb} in ${after} of 31 rounds`);
      assert.equal(new Set(gaps.map(Math.abs)).size, 1, `${p} ${k}: one distance, got ${[...new Set(gaps)]}`);
    }
    assert.equal(a.geo.ratio[p].side, 'marginal', `${p} geomean`);
  }
  // The engine compare on the same JS: its 2 cells are next to each other, so it reads 1.00.
  for (const k of cases) assert.equal(a.ratio['ep9rt-shim/node-jitless-shim'][k].median.toFixed(2), '1.00');
});

test('parseCell and parseB0Line', T, () => {
  assert.deepEqual(parseCell('node-jitless=native:/x/node,--jitless'), { name: 'node-jitless', mode: 'native', argv: ['/x/node', '--jitless'] });
  for (const bad of ['node', '=shim:node', 'a=jit:node', 'a=shim:', 'a b=shim:node']) assert.throws(() => parseCell(bad), UsageError, bad);
  assert.deepEqual(parseB0Line('x\nb0 ns=1500 iters=10 sink=2250 bad=0\n'), { ns: 1500, iters: 10, sink: 2250, bad: 0 });
  assert.throws(() => parseB0Line('b0 ns=x'), /no "b0 ns=" line/);
  assert.throws(() => parseB0Line('b0 ns=1500 iters=10 sink=200'), /no "b0 ns=" line/, 'the old line (no bad)');
  assert.equal(normalize(' a\r\nb \n'), 'a\nb');
  // 200 + (6 + 3) + (6 + 2) + 8; a value with ': ' in it counts whole.
  assert.equal(sizeOfText('status 200\nx-case: HR1\nx-mode: ok\n\nbody HR1'), 225);
  assert.equal(sizeOfText('status 201\na: b: c\n\n'), 201 + 1 + 4);
  assert.throws(() => sizeOfText('hi'), /not a check text/);
});

test('cells: the expected text, REFUSED, FAILED (exit, timeout, later round), samples', T, () => {
  const w = tmp();
  const o = {
    ...parseArgs(['cells']),
    cell: [
      fake('ref', 'native'),
      fake('fast', 'shim', '--us=2'),
      fake('other', 'shim', '--text=other', '--text-case=HR2'),
      fake('dies', 'shim', '--exit=4'),
      fake('slow', 'shim', '--sleep=5'),
      fake('late', 'shim', '--fail-timed'),
    ],
    cases: 'HR1,HR2',
    expectFrom: 'ref',
    rounds: 6,
    warmupRounds: 1,
    warm: 1,
    iters: 10,
    runTimeout: 2,
    work: w,
  };
  const out = cmdCells(o);
  assert.equal(out.schema, SCHEMA);
  assert.equal(readFileSync(path.join(w, 'expected-HR2.txt'), 'utf8'), 'status 200\nx-case: HR2\nx-mode: ok\n\nbody HR2\n');
  assert.deepEqual(Object.keys(out.refused).sort(), ['other HR2']);
  assert.match(out.refused['other HR2'], /^check run: printed "status 200/);
  assert.deepEqual(Object.keys(out.failed).sort(), ['dies HR1', 'dies HR2', 'late HR1', 'late HR2', 'slow HR1', 'slow HR2']);
  assert.match(out.failed['slow HR1'], /timeout after 2 s/);
  assert.match(out.failed['late HR1'], /^round 1: exit 5/);
  // ref x 2 cases, fast x 2, other HR1: 5 units x 7 rounds (1 warm-up).
  assert.equal(out.samples.length, 35);
  assert.equal(out.samples.filter((s) => s.warmup).length, 5);
  const fastHr1 = out.samples.filter((s) => s.cell === 'fast' && s.case === 'HR1');
  assert.ok(fastHr1.every((s) => s.ns === 3 * 1000 * 10 && s.iters === 10));
  assert.deepEqual(out.cells[0], { name: 'ref', mode: 'native', argv: [path.basename(process.execPath), FAKE] });
});

test('cells: each timed run is checked (the text after the timed calls, bad, sink, iters); a later FAILED keeps no sample', T, () => {
  const w = tmp();
  const count = path.join(w, 'count');
  const o = {
    ...parseArgs(['cells']),
    cell: [
      fake('ref', 'native'),
      fake('good', 'shim'),
      fake('endtext', 'shim', '--text-timed=other'),
      fake('sink', 'shim', '--sink=999'),
      fake('bad', 'shim', '--bad=1'),
      fake('iters', 'shim', '--iters-off'),
      fake('later', 'shim', '--fail-after=3', `--count=${count}`),
    ],
    cases: 'HR1',
    expectFrom: 'ref',
    rounds: 6,
    warmupRounds: 1,
    warm: 2,
    iters: 10,
    runTimeout: 10,
    work: w,
  };
  const out = cmdCells(o);
  assert.deepEqual(Object.keys(out.refused).sort(), ['bad HR1', 'endtext HR1', 'sink HR1']);
  assert.match(out.refused['endtext HR1'], /^round 1: after the timed calls printed "status 200\\nx-case: HR1\\nx-mode: ok\\n\\nother HR1"$/);
  // (2 warm + 10 timed calls) x size 225 (200 + 9 + 8 + 8).
  assert.match(out.refused['sink HR1'], /^round 1: sink 999, want 2700 \(12 calls x size 225\)$/);
  assert.match(out.refused['bad HR1'], /^round 1: bad 1 /);
  assert.deepEqual(Object.keys(out.failed).sort(), ['iters HR1', 'later HR1']);
  assert.match(out.failed['iters HR1'], /^round 1: iters 11, want 10$/);
  assert.match(out.failed['later HR1'], /^round 4: exit 5/);
  assert.equal(out.samples.filter((s) => s.cell === 'later').length, 0, 'the 3 samples of a cell that fails in round 4 are dropped');
  assert.equal(out.samples.filter((s) => s.cell === 'good').length, 7);
  assert.equal(out.samples.filter((s) => s.cell === 'ref').length, 7);
  assert.equal(out.samples.length, 14);
});

test('cells: an --expect-from check that fails stops the run', T, () => {
  const o = { ...parseArgs(['cells']), cell: [fake('ref', 'native', '--exit=3')], cases: 'HR1', expectFrom: 'ref', runTimeout: 10, work: tmp() };
  assert.throws(() => cmdCells(o), /the check run of ref HR1 exited 3/);
  assert.throws(() => cmdCells({ ...o, expectFrom: 'x' }), UsageError);
  assert.throws(() => cmdCells({ ...o, cases: 'HR9' }), UsageError);
});

/** A made-up cells file: per (cell, case, round) us = base[cell] x (1 + case/10) x (1 + round/100). */
function madeUp(rounds = 10, cells = ['node', 'node-jitless', 'node-shim', 'node-jitless-shim', 'ep9rt-shim']) {
  const base = { node: 2, 'node-jitless': 8, 'node-shim': 1, 'node-jitless-shim': 4, 'ep9rt-shim': 20 };
  const cases = ['HR1', 'HR2', 'HR3', 'HR4', 'HR5'];
  const samples = [];
  for (let r = 0; r <= rounds; r++) {
    for (const c of cells) {
      for (const [i, k] of cases.entries()) {
        const us = base[c] * (1 + (i + 1) / 10) * (1 + r / 100);
        samples.push({ round: r, warmup: r === 0, cell: c, case: k, ns: us * 1000 * 100, iters: 100 });
      }
    }
  }
  return { schema: SCHEMA, kind: 'cells', cases, cells: cells.map((name) => ({ name, mode: name.endsWith('shim') ? 'shim' : 'native', argv: ['x'] })), rounds, warmup_rounds: 1, warm: 1, iters: 100, expect_from: 'node', expected: {}, refused: {}, failed: {}, samples };
}

test('summary: us per call, intervals, paired ratios, geomean, j_us', T, () => {
  const b0 = madeUp(10);
  const a = analyze(b0);
  assert.deepEqual(a.pairs, DEFAULT_RATIOS);
  // HR1 of node: 2 x 1.1 x (1 + r/100), r = 1..10; the median of 10 is the mean of ranks 5 and 6.
  const hr1 = a.us.HR1.node;
  assert.equal(hr1.n, 10);
  assert.ok(Math.abs(hr1.median - 2.2 * 1.055) < 1e-9);
  assert.ok(Math.abs(hr1.interval[0] - 2.2 * 1.02) < 1e-9 && Math.abs(hr1.interval[1] - 2.2 * 1.09) < 1e-9, 'ranks 2 and 9');
  // Every paired ratio is base(A) / base(B) in every round: no spread.
  const v = a.ratio['ep9rt-shim/node-jitless-shim'].HR3;
  assert.ok(Math.abs(v.median - 5) < 1e-9);
  assert.equal(v.side, 'above');
  assert.equal(v.void, false);
  assert.ok(Math.abs(a.ratio['node-shim/node'].HR5.median - 0.5) < 1e-9);
  assert.equal(a.ratio['node-shim/node'].HR5.side, 'below');
  assert.ok(Math.abs(a.geo.ratio['ep9rt-shim/node'].median - 10) < 1e-9);
  const g = a.geo.us.node.median;
  const want = 2 * Math.exp([1.1, 1.2, 1.3, 1.4, 1.5].reduce((s, x) => s + Math.log(x), 0) / 5) * 1.055;
  assert.ok(Math.abs(g - want) < 1e-9);
  assert.ok(Math.abs(a.jUs.HR2 - 20 * 1.2 * 1.055) < 1e-9);
  const s = summarize({ meta: ['host test'], b0 });
  assert.match(s.text, /provisional \(no gate host\)/);
  assert.match(s.text, /meta: host test/);
  assert.match(s.text, /ep9rt-shim\/node-jitless-shim\n {4}HR1 {6}5\.000 \[5\.000-5\.000\] n=10 iqr 0\.0% above/);
  assert.equal(s.json.j_us.HR1, a.jUs.HR1);
  // The same JS on both sides is an engine compare; the shim against native classes is not.
  assert.ok(Math.abs(a.ratio['ep9rt-shim/node-shim'].HR1.median - 20) < 1e-9);
  assert.deepEqual(a.kind, {
    'ep9rt-shim/node-jitless-shim': 'shim',
    'ep9rt-shim/node-shim': 'shim',
    'node-shim/node': 'mixed',
    'node-jitless-shim/node-jitless': 'mixed',
    'ep9rt-shim/node-jitless': 'mixed',
    'ep9rt-shim/node': 'mixed',
  });
  assert.deepEqual(s.json.ratio_kind, a.kind);
  const same = s.text.indexOf(' the same JS (the shim) on both sides: an engine compare\n  ep9rt-shim/node-jitless-shim\n');
  const mixed = s.text.indexOf(' different classes on the 2 sides (the shim against native ones): not an engine compare (information)\n  node-shim/node\n');
  assert.ok(same > 0 && mixed > same, 'the engine compares first, then the mixed ratios under their own line');
  assert.ok(s.text.indexOf('  ep9rt-shim/node-shim\n') < mixed && s.text.indexOf('  ep9rt-shim/node\n') > mixed);
});

test('summary: a missing cell drops its ratios; few rounds give no interval', T, () => {
  const b0 = madeUp(5, ['node', 'node-shim']);
  const a = analyze(b0);
  assert.deepEqual(a.pairs, ['node-shim/node']);
  assert.equal(a.ratio['node-shim/node'].HR1.side, 'insufficient data');
  assert.equal(a.us.HR1.node.interval, null);
  assert.deepEqual(a.jUs, {});
  assert.match(summarize({ b0 }).text, /j_us \(the ep9rt-shim medians, the CP-0 input j\): HR1 -/);
  assert.throws(() => summarize({ b0: { schema: 'x' } }), /not a ep9-httpb0\/v1 file/);
});

test('b0-run.mjs: the command line (exit codes, files)', T, () => {
  const run = (...args) => spawnSync(process.execPath, [here('./b0-run.mjs'), ...args], { encoding: 'utf8', timeout: 25_000 });
  for (const args of [[], ['x'], ['cells'], ['cells', '--rounds', '5', '--cell', 'a=shim:x', '--cases', 'HR1', '--expect-from', 'a', '--work', 'w', '--out', 'o'], ['summary', '--bogus', '1'], ['cells', '--warm', 'x']]) {
    assert.equal(run(...args).status, 2, args.join(' '));
  }
  const w = tmp();
  const out = path.join(w, 'b0.json');
  const r = run('cells', '--cell', fake('ref', 'native'), '--cell', fake('bad', 'shim', '--text=x'), '--cases', 'HR1', '--expect-from', 'ref', '--rounds', '6', '--warm', '1', '--iters', '5', '--work', w, '--out', out);
  assert.equal(r.status, 1, 'a REFUSED cell gives exit 1');
  assert.deepEqual(Object.keys(JSON.parse(readFileSync(out, 'utf8')).refused), ['bad HR1']);
  const b = path.join(w, 'made.json');
  writeFileSync(b, JSON.stringify(madeUp(6)));
  const s = run('summary', '--b0', b, '--ratio', 'ep9rt-shim/node', '--txt', path.join(w, 's.txt'), '--json', path.join(w, 's.json'));
  assert.equal(s.status, 0, s.stderr);
  assert.deepEqual(Object.keys(JSON.parse(readFileSync(path.join(w, 's.json'), 'utf8')).ratio), ['ep9rt-shim/node']);
  assert.equal(parseArgs(['cells']).warm, 100000, 'the warm count of the read (A3: no tier change of node in the timed calls)');
});
