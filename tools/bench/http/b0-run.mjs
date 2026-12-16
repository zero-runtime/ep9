#!/usr/bin/env node
// ep9 code (R40 W4-0): the runner and the reader of B0 (the in-process cost of one hono request,
// b0.mjs). The VM job runs it on ep9-x64 and ep9-arm64 (never CI, never the Mac for a number);
// the statistics are tools/bench/lib/stats.mjs (PERF-NOISE).
//
//   node b0-run.mjs cells   --cell NAME=MODE:CMD[,ARG...] [--cell ...] --cases HR1,...,HR5
//                           --expect-from NAME [--rounds 31] [--warmup-rounds 1] [--warm 100000]
//                           [--iters 20000] [--run-timeout 600] --work DIR --out FILE
//   node b0-run.mjs summary [--meta FILE] --b0 FILE [--ratio A/B ...] [--j-cell NAME]
//                           --txt FILE --json FILE
//
// cells. A cell is an engine command and a mode (native or shim) of b0.mjs; one run is
// `CMD ARG... b0.mjs <case> <mode> <warm> <iters>`. First the check run (`... check`) of the
// --expect-from cell gives the expected text of each case (<work>/expected-<case>.txt); then the
// check run of each (cell, case) must print that text (CRLF -> LF, trimmed), and every timed run
// must print it twice (before the warm calls and after the timed calls, b0.mjs) with bad=0 and
// sink = (warm + iters) x the size of the expected text (sizeOfText) on its b0 line, else the
// (cell, case) is REFUSED; a run that exits with a code other than 0, prints no b0 line or
// another iters, or passes --run-timeout seconds (then the runner kills the child it started)
// makes it FAILED. A REFUSED or FAILED (cell, case) gets no more runs and no number (its samples
// of earlier rounds are dropped). A round runs each (cell, case) once: the cases in an order that
// turns by one per round, and per case its cells one after the other, in the --cell order in even
// rounds and reversed in odd rounds (cellSchedule). The warm-up rounds are dropped. Exit 1 when a (cell, case) is REFUSED or FAILED (the
// file is written first).
// summary. Per case and cell: us per call (ns / iters / 1000) per round, the median and its
// order-statistic 95% interval. Per case and ratio A/B: the paired per-round ratios
// us(A) / us(B) with stats.mjs verdict against 1.00 (the side, the IQR void rule); the per-round
// geomean over the cases (information). A ratio of 2 shim cells compares the engines on the same
// JS; a ratio of a shim cell and a native cell has different classes on its 2 sides, so it is not
// an engine compare (printed apart, as information). Every number is "provisional (no gate host)".
// summary.json holds j_us: the --j-cell medians per case (the CP-0 input j, R40 3.5).
import { spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { geomean, median, medianRanks, sorted, verdict } from '../lib/stats.mjs';

export const SCHEMA = 'ep9-httpb0/v1';
export const LABEL = 'provisional (no gate host)';
export const B0_SCRIPT = fileURLToPath(new URL('./b0.mjs', import.meta.url));
export const DEFAULT_RATIOS = [
  'ep9rt-shim/node-jitless-shim',
  'ep9rt-shim/node-shim',
  'node-shim/node',
  'node-jitless-shim/node-jitless',
  'ep9rt-shim/node-jitless',
  'ep9rt-shim/node',
];
/** The kinds of a ratio by the modes of its 2 cells, in print order. */
export const RATIO_KINDS = {
  shim: 'the same JS (the shim) on both sides: an engine compare',
  native: "each engine's own classes on both sides",
  mixed: 'different classes on the 2 sides (the shim against native ones): not an engine compare (information)',
};
/** The line a timed run of b0.mjs prints between its 2 check texts. */
export const AFTER = 'b0: after the timed calls';
const MODES = ['native', 'shim'];

export class UsageError extends Error {}

// ---- order ----

export function rotate(xs, k) {
  const n = xs.length;
  const s = ((k % n) + n) % n;
  return [...xs.slice(s), ...xs.slice(0, s)];
}

/** The run order: per round the cases in an order that turns by one each round; per case its
 * cells next to each other, in the given order in even rounds and reversed in odd rounds. So the
 * 2 cells of a ratio run close in time, and each leads in about half of the rounds (a fixed lead
 * with a drift over the read made a ratio for equal engines: review finding 1). */
export function cellSchedule(cells, cases, rounds) {
  const out = [];
  for (let r = 0; r < rounds; r++) {
    const cs = r % 2 === 0 ? cells : [...cells].reverse();
    for (const k of rotate(cases, r)) for (const cell of cs) out.push({ round: r, unit: { cell, k } });
  }
  return out;
}

/** The ep9-bench output rule: CRLF -> LF, then a trim. */
export const normalize = (s) => s.replaceAll('\r\n', '\n').trim();

export function parseCell(spec) {
  const eq = spec.indexOf('=');
  const colon = spec.indexOf(':', eq + 1);
  if (eq < 1 || colon < 0) throw new UsageError(`--cell wants NAME=MODE:CMD[,ARG...], got ${spec}`);
  const name = spec.slice(0, eq);
  const mode = spec.slice(eq + 1, colon);
  const argv = spec.slice(colon + 1).split(',');
  if (!/^[A-Za-z0-9_.-]+$/.test(name)) throw new UsageError(`--cell: bad name ${name}`);
  if (!MODES.includes(mode)) throw new UsageError(`--cell ${name}: the mode must be native or shim, got ${mode}`);
  if (!argv[0]) throw new UsageError(`--cell ${name}: no command`);
  return { name, mode, argv };
}

/** One b0.mjs run; the runner kills the child it started (its own PID) after timeoutS. */
export function runB0(cell, args, timeoutS) {
  const r = spawnSync(cell.argv[0], [...cell.argv.slice(1), B0_SCRIPT, ...args.map(String)], {
    stdio: ['ignore', 'pipe', 'pipe'],
    encoding: 'utf8',
    maxBuffer: 1 << 26,
    timeout: timeoutS * 1000,
    killSignal: 'SIGKILL',
  });
  if (r.error && r.error.code === 'ETIMEDOUT') return { status: null, signal: 'timeout', stdout: r.stdout ?? '', stderr: `timeout after ${timeoutS} s` };
  if (r.error) return { status: null, signal: r.error.code ?? 'error', stdout: '', stderr: r.error.message };
  return { status: r.status, signal: r.signal, stdout: r.stdout ?? '', stderr: r.stderr ?? '' };
}

const tail = (s) => s.trim().split('\n').slice(-5).join(' | ');
const log = (s) => process.stderr.write(`b0-run: ${s}\n`);

export function parseB0Line(stderr) {
  const m = /^b0 ns=(\d+) iters=(\d+) sink=(\d+) bad=(\d+)$/m.exec(stderr);
  if (!m) throw new Error(`no "b0 ns=" line in: ${tail(stderr)}`);
  return { ns: Number(m[1]), iters: Number(m[2]), sink: Number(m[3]), bad: Number(m[4]) };
}

/** The size of a check text as b0.mjs counts it: the status + the length of each header name and
 * value + the body length (the text is "status <n>", "<name>: <value>" lines, "", the body). */
export function sizeOfText(text) {
  const lines = text.split('\n');
  const m = /^status (\d+)$/.exec(lines[0]);
  if (!m) throw new Error(`not a check text: ${JSON.stringify(text.slice(0, 80))}`);
  let size = Number(m[1]);
  let i = 1;
  for (; i < lines.length && lines[i] !== ''; i++) {
    const c = lines[i].indexOf(': ');
    if (c < 1) throw new Error(`not a header line: ${JSON.stringify(lines[i])}`);
    size += c + (lines[i].length - c - 2);
  }
  return size + lines.slice(i + 1).join('\n').length;
}

export function cmdCells(o) {
  mkdirSync(o.work, { recursive: true });
  const cells = o.cell.map(parseCell);
  const names = cells.map((c) => c.name);
  if (new Set(names).size !== names.length) throw new UsageError('--cell names must differ');
  const from = cells.find((c) => c.name === o.expectFrom);
  if (!from) throw new UsageError(`--expect-from ${o.expectFrom} is not a --cell`);
  const cases = o.cases.split(',');
  for (const k of cases) if (!/^HR[1-5]$/.test(k)) throw new UsageError(`--cases: unknown case ${k}`);
  const expected = {};
  for (const k of cases) {
    const r = runB0(from, [k, from.mode, 'check'], o.runTimeout);
    if (r.status !== 0) throw new Error(`cells: the check run of ${from.name} ${k} exited ${r.status ?? r.signal}: ${tail(r.stderr)}`);
    expected[k] = normalize(r.stdout);
    writeFileSync(path.join(o.work, `expected-${k}.txt`), expected[k] + '\n');
  }
  const size = {};
  for (const k of cases) size[k] = sizeOfText(expected[k]);
  const refused = {};
  const failed = {};
  const show = (s) => JSON.stringify(s.slice(0, 300));
  // A check run prints the expected text; a timed run prints it, the AFTER line and it again.
  const check = (c, k, r, what, timed) => {
    const key = `${c.name} ${k}`;
    const out = normalize(r.stdout);
    const parts = out.split(`\n${AFTER}\n`).map(normalize);
    if (r.status !== 0) failed[key] ??= `${what}: exit ${r.status ?? r.signal}: ${tail(r.stderr)}`;
    else if (!timed && out !== expected[k]) refused[key] ??= `${what}: printed ${show(out)}`;
    else if (timed && parts[0] !== expected[k]) refused[key] ??= `${what}: printed ${show(parts[0])}`;
    else if (timed && (parts.length !== 2 || parts[1] !== expected[k])) refused[key] ??= `${what}: after the timed calls printed ${show(parts.slice(1).join(`\n${AFTER}\n`))}`;
    return !(key in refused || key in failed);
  };
  const units = [];
  for (const c of cells) for (const k of cases) units.push({ cell: c, k });
  for (const { cell: c, k } of units) check(c, k, runB0(c, [k, c.mode, 'check'], o.runTimeout), 'check run', false);
  const total = o.warmupRounds + o.rounds;
  const samples = [];
  let last = -1;
  for (const { round, unit } of cellSchedule(cells, cases, total)) {
    if (round !== last) {
      last = round;
      log(`round ${round + 1}/${total}${round < o.warmupRounds ? ' (warm-up)' : ''}`);
    }
    const { cell: c, k } = unit;
    const key = `${c.name} ${k}`;
    if (key in refused || key in failed) continue;
    const r = runB0(c, [k, c.mode, o.warm, o.iters], o.runTimeout);
    if (!check(c, k, r, `round ${round + 1}`, true)) continue;
    let b;
    try {
      b = parseB0Line(r.stderr);
    } catch (e) {
      failed[key] ??= `round ${round + 1}: ${e.message}`;
      continue;
    }
    if (b.iters !== o.iters) {
      failed[key] ??= `round ${round + 1}: iters ${b.iters}, want ${o.iters}`;
      continue;
    }
    if (b.bad !== 0) {
      refused[key] ??= `round ${round + 1}: bad ${b.bad} (calls with another answer size than the first call)`;
      continue;
    }
    if (b.sink !== (o.warm + o.iters) * size[k]) {
      refused[key] ??= `round ${round + 1}: sink ${b.sink}, want ${(o.warm + o.iters) * size[k]} (${o.warm + o.iters} calls x size ${size[k]})`;
      continue;
    }
    samples.push({ round, warmup: round < o.warmupRounds, cell: c.name, case: k, ns: b.ns, iters: b.iters });
  }
  // A (cell, case) that failed in a later round keeps no number: drop its samples.
  const kept = samples.filter((s) => !(`${s.cell} ${s.case}` in refused || `${s.cell} ${s.case}` in failed));
  return {
    schema: SCHEMA,
    kind: 'cells',
    cases,
    cells: cells.map((c) => ({ name: c.name, mode: c.mode, argv: c.argv.map((a, i) => (i === 0 ? path.basename(a) : a)) })),
    rounds: o.rounds,
    warmup_rounds: o.warmupRounds,
    warm: o.warm,
    iters: o.iters,
    run_timeout_s: o.runTimeout,
    expect_from: o.expectFrom,
    expected,
    refused,
    failed,
    samples: kept,
  };
}

// ---- summary ----

/** The order-statistic interval of the median of any sample (stats.mjs medianRanks). */
export function medianInterval(xs) {
  const s = sorted(xs);
  const ranks = medianRanks(s.length);
  return { n: s.length, median: s.length ? median(s) : null, interval: ranks && [s[ranks[0] - 1], s[ranks[1] - 1]] };
}

/** us per call of each measured sample: { [case]: { [cell]: Map(round -> us) } }. */
export function perRound(b0) {
  const out = {};
  for (const k of b0.cases) {
    out[k] = {};
    for (const c of b0.cells) out[k][c.name] = new Map();
  }
  for (const s of b0.samples) if (!s.warmup) out[s.case][s.cell].set(s.round, s.ns / s.iters / 1000);
  return out;
}

const pairRatios = (a, b) => [...a.keys()].filter((r) => b.has(r)).sort((x, y) => x - y).map((r) => a.get(r) / b.get(r));

export function analyze(b0, ratios = DEFAULT_RATIOS, jCell = 'ep9rt-shim') {
  const pr = perRound(b0);
  const cellNames = b0.cells.map((c) => c.name);
  const us = {};
  for (const k of b0.cases) {
    us[k] = {};
    for (const c of cellNames) us[k][c] = medianInterval([...pr[k][c].values()]);
  }
  const modeOf = Object.fromEntries(b0.cells.map((c) => [c.name, c.mode]));
  const pairs = ratios
    .map((r) => {
      const [a, b] = r.split('/');
      if (!a || !b) throw new UsageError(`--ratio wants A/B, got ${r}`);
      return { name: r, a, b };
    })
    .filter((p) => cellNames.includes(p.a) && cellNames.includes(p.b))
    .map((p) => ({ ...p, kind: modeOf[p.a] !== modeOf[p.b] ? 'mixed' : modeOf[p.a] }));
  const ratio = {};
  for (const p of pairs) {
    ratio[p.name] = {};
    for (const k of b0.cases) {
      const xs = pairRatios(pr[k][p.a], pr[k][p.b]);
      ratio[p.name][k] = xs.length ? verdict(xs, 1) : { n: 0, median: null, interval: null, side: 'no data', void: false, iqrPct: null };
    }
  }
  // Per-round geomean over the cases (information): only rounds where every case has a value.
  const allRounds = (maps) => {
    const rs = [...maps[0].keys()].filter((r) => maps.every((m) => m.has(r)));
    return rs.sort((x, y) => x - y);
  };
  const geo = { us: {}, ratio: {} };
  for (const c of cellNames) {
    const maps = b0.cases.map((k) => pr[k][c]);
    geo.us[c] = medianInterval(allRounds(maps).map((r) => geomean(maps.map((m) => m.get(r)))));
  }
  for (const p of pairs) {
    const ma = b0.cases.map((k) => pr[k][p.a]);
    const mb = b0.cases.map((k) => pr[k][p.b]);
    const rs = allRounds([...ma, ...mb]);
    const xs = rs.map((r) => geomean(ma.map((m, i) => m.get(r) / mb[i].get(r))));
    geo.ratio[p.name] = xs.length ? verdict(xs, 1) : { n: 0, median: null, interval: null, side: 'no data', void: false, iqrPct: null };
  }
  const jUs = {};
  if (cellNames.includes(jCell)) for (const k of b0.cases) jUs[k] = us[k][jCell].median;
  const kind = Object.fromEntries(pairs.map((p) => [p.name, p.kind]));
  return { us, ratio, geo, pairs: pairs.map((p) => p.name), kind, jCell, jUs };
}

const f = (x) => (x === null || x === undefined ? '-' : x >= 100 ? x.toFixed(1) : x >= 10 ? x.toFixed(2) : x.toFixed(3));
const iv = (m) => (m.median === null ? 'no data' : `${f(m.median)} [${m.interval ? `${f(m.interval[0])}-${f(m.interval[1])}` : 'no interval'}] n=${m.n}`);
const rv = (v) =>
  v.median === null
    ? 'no data'
    : `${f(v.median)} [${v.interval ? `${f(v.interval[0])}-${f(v.interval[1])}` : 'no interval'}] n=${v.n} iqr ${v.iqrPct.toFixed(1)}%${v.void ? ' VOID' : ''} ${v.side}`;

export function summarize({ meta = [], b0, ratios = DEFAULT_RATIOS, jCell = 'ep9rt-shim' }) {
  if (!b0 || b0.schema !== SCHEMA) throw new Error(`--b0: not a ${SCHEMA} file`);
  const a = analyze(b0, ratios, jCell);
  const L = [];
  L.push(`HTTP-B0 summary (${SCHEMA}): every number is ${LABEL}`);
  for (const m of meta) L.push(`meta: ${m}`);
  L.push(`cells: ${b0.cells.map((c) => `${c.name}=${c.mode}:${c.argv.join(',')}`).join(' ')}`);
  L.push(`rounds ${b0.rounds} (+${b0.warmup_rounds} warm-up, dropped), ${b0.warm} untimed and ${b0.iters} timed calls per run, expected text from ${b0.expect_from}`);
  const bad = (o) => Object.entries(o).map(([k, v]) => `  ${k}: ${v}`);
  L.push(`REFUSED: ${Object.keys(b0.refused).length || 'none'}`, ...bad(b0.refused));
  L.push(`FAILED: ${Object.keys(b0.failed).length || 'none'}`, ...bad(b0.failed));
  L.push('');
  L.push('us per app.fetch call: median [95% order-statistic interval] n');
  for (const k of b0.cases) {
    L.push(`  ${k}`);
    for (const c of b0.cells) L.push(`    ${c.name.padEnd(20)} ${iv(a.us[k][c.name])}`);
  }
  L.push('  geomean of the cases per round (information)');
  for (const c of b0.cells) L.push(`    ${c.name.padEnd(20)} ${iv(a.geo.us[c.name])}`);
  L.push('');
  L.push('paired per-round ratios us(A) / us(B): median [interval] n, IQR, side against 1.00');
  for (const [kind, words] of Object.entries(RATIO_KINDS)) {
    const ps = a.pairs.filter((p) => a.kind[p] === kind);
    if (!ps.length) continue;
    L.push(` ${words}`);
    for (const p of ps) {
      L.push(`  ${p}`);
      for (const k of b0.cases) L.push(`    ${k.padEnd(8)} ${rv(a.ratio[p][k])}`);
      L.push(`    ${'geomean'.padEnd(8)} ${rv(a.geo.ratio[p])} (information)`);
    }
  }
  L.push('');
  L.push(`j_us (the ${jCell} medians, the CP-0 input j): ${b0.cases.map((k) => `${k} ${f(a.jUs[k] ?? null)}`).join(', ')}`);
  const json = {
    schema: SCHEMA,
    kind: 'summary',
    label: LABEL,
    meta,
    cases: b0.cases,
    cells: b0.cells,
    rounds: b0.rounds,
    warm: b0.warm,
    iters: b0.iters,
    refused: b0.refused,
    failed: b0.failed,
    us: a.us,
    ratio: a.ratio,
    ratio_kind: a.kind,
    geomean: a.geo,
    j_cell: jCell,
    j_us: a.jUs,
  };
  return { text: L.join('\n') + '\n', json };
}

// ---- command line ----

const LISTS = new Set(['cell', 'ratio']);
const NUMS = new Set(['rounds', 'warmup-rounds', 'warm', 'iters', 'run-timeout']);
const camel = (k) => k.replace(/-([a-z])/g, (_, c) => c.toUpperCase());

export function parseArgs(argv) {
  const [cmd, ...rest] = argv;
  const o = { cmd, cell: [], ratio: [], rounds: 31, warmupRounds: 1, warm: 100000, iters: 20000, runTimeout: 600, jCell: 'ep9rt-shim' };
  for (let i = 0; i < rest.length; i++) {
    const a = rest[i];
    if (!a.startsWith('--') || i + 1 >= rest.length) throw new UsageError(`bad argument ${a}`);
    const k = a.slice(2);
    const v = rest[++i];
    if (LISTS.has(k)) o[camel(k)].push(v);
    else if (NUMS.has(k)) {
      if (!/^\d+$/.test(v)) throw new UsageError(`--${k} wants a whole number, got ${v}`);
      o[camel(k)] = Number(v);
    } else if (['cases', 'expect-from', 'work', 'out', 'meta', 'b0', 'txt', 'json', 'j-cell'].includes(k)) o[camel(k)] = v;
    else throw new UsageError(`unknown flag --${k}`);
  }
  return o;
}

const need = (o, ...keys) => {
  for (const k of keys) if (o[k] === undefined || (Array.isArray(o[k]) && !o[k].length)) throw new UsageError(`${o.cmd} needs --${k.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`);
};

export async function main(argv) {
  const o = parseArgs(argv);
  switch (o.cmd) {
    case 'cells': {
      need(o, 'cell', 'cases', 'expectFrom', 'work', 'out');
      if (o.rounds < 6) throw new UsageError('--rounds must be at least 6 (no 95% interval below)');
      if (o.iters < 1 || o.runTimeout < 1) throw new UsageError('--iters and --run-timeout must be at least 1');
      const out = cmdCells(o);
      writeFileSync(o.out, JSON.stringify(out, null, 1) + '\n');
      return Object.keys(out.refused).length || Object.keys(out.failed).length ? 1 : 0;
    }
    case 'summary': {
      need(o, 'b0', 'txt', 'json');
      const meta = o.meta ? readFileSync(o.meta, 'utf8').trim().split('\n') : [];
      const s = summarize({ meta, b0: JSON.parse(readFileSync(o.b0, 'utf8')), ratios: o.ratio.length ? o.ratio : DEFAULT_RATIOS, jCell: o.jCell });
      writeFileSync(o.txt, s.text);
      writeFileSync(o.json, JSON.stringify(s.json, null, 1) + '\n');
      process.stdout.write(s.text);
      return 0;
    }
    default:
      throw new UsageError('usage: node b0-run.mjs cells | summary [flags] (see the header)');
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (e) => {
      process.stderr.write(`b0-run: ${e.message}\n`);
      process.exit(e instanceof UsageError ? 2 : 1);
    },
  );
}
