// Makes the table of a reading from the rows.json of its machines.
//
//   node tools/node-bench/table.mjs [--below <file>] [--title <text>] <rows.json>...   > table.md
//
// The rows of all files with the same system (linux-x64, linux-arm64) are one reading. A row that was measured on more than
// one machine counts once: the ratios of all its rounds are put together, and the median and the interval come from all. A file
// that is named twice, or a copy of it, is one reading: it counts once.
// --below writes the names of the rows under 1.20 and of those that are not clear, for `run.mjs --rows` on other machines.
// Not only the rows under 1.00: of 380 values between 1.00 and 1.45, 8 were under 1.00 on a second machine, and a list of the
// low rows alone never finds them.
import { readFileSync, writeFileSync } from 'node:fs';
import { geomean, median, medianRanks, sorted } from '../bench/lib/stats.mjs';

const argv = process.argv.slice(2);
const take = (k) => { const i = argv.indexOf(k); return i < 0 ? null : argv.splice(i, 2)[1]; };
const belowFile = take('--below');
const title = take('--title') ?? 'node-bench';
if (!argv.length) { console.error('usage: the head of table.mjs'); process.exit(2); }

const PAIRS = ['t0/jitless', 't1/sparkplug', 't1/node'];
const GATE = PAIRS.slice(0, 2);
const NEAR = 1.2;
const targets = new Map();
const files = {};
const left = new Map();
let notMeasured = {};
const metas = [];
const fileOf = (n) => n.split(' ')[0];
const readings = new Map();
for (const f of argv) {
  const j = JSON.parse(readFileSync(f, 'utf8'));
  const id = `${j.target} ${j.part} ${j.date}`;
  if (readings.has(id)) { console.error(`table.mjs: ${f} is the same reading as ${readings.get(id)}: it counts once`); continue; }
  readings.set(id, f);
  metas.push(j);
  const t = targets.get(j.target) ?? new Map();
  targets.set(j.target, t);
  Object.assign(files, j.files);
  for (const l of j.left) {
    // With a name it is one configuration, without one the whole file.
    if (!left.has(l.file)) left.set(l.file, { why: l.why, names: l.name ? new Set() : null });
    if (l.name) left.get(l.file).names?.add(l.name);
  }
  if (Object.keys(j.not_measured ?? {}).length) notMeasured = j.not_measured;
  const got = new Set(j.rows.map((r) => r.name));
  const lost = j.expected.filter((n) => !got.has(n)).map((name) => ({ name, file: fileOf(name), why: { all: 'the run stopped before this row' }, engines: {}, pairs: {} }));
  if (lost.length) console.error(`table.mjs: ${f} is not finished: ${lost.length} of ${j.expected.length} rows are missing`);
  for (const r of [...j.rows, ...lost]) t.set(r.name, [...(t.get(r.name) ?? []), { ...r, cpuModel: j.cpu }]);
}
const names = [...targets.keys()].sort().reverse();

// A failure of ep9 counts when the engine beside it runs the program; the other failures leave a row with no reference.
const REF = { t0: 'jitless', t1: 'sparkplug' };

/** One row of one system from all its readings. */
function join(all) {
  // `all` = this machine did not read the row (no time left): it says nothing beside a machine that did.
  const read = all.filter((r) => !r.why.all);
  const rs = read.length ? read : all;
  const out = { name: rs[0].name, file: rs[0].file, all: read.length ? null : all[0].why.all, fail: {}, noRef: {}, pairs: {}, engines: {} };
  // Each reading says for itself what failed: node can fail on one machine and ep9 on another.
  for (const r of read) for (const [e, why] of Object.entries(r.why)) { if (!REF[e]) out.noRef[e] = why; else if (!r.why[REF[e]]) out.fail[e] = why; }
  for (const p of PAIRS) {
    const ps = rs.map((r) => r.pairs[p]).filter(Boolean);
    if (!ps.length) continue;
    const s = sorted(ps.flatMap((x) => x.rounds));
    const ranks = medianRanks(s.length);
    const [lo, hi] = ranks ? [s[ranks[0] - 1], s[ranks[1] - 1]] : [s[0], s.at(-1)];
    const ratio = median(s);
    // A pair with a failure in one engine on one machine keeps the failure.
    out.pairs[p] = { ratio, lo, hi, n: s.length, machines: ps.length, cpu: median(ps.map((x) => x.cpu)), short: ps.every((x) => x.short), sure: lo >= 1 || hi < 1 };
  }
  for (const n of new Set(rs.flatMap((r) => Object.keys(r.engines)))) {
    const es = rs.map((r) => r.engines[n]).filter(Boolean);
    out.engines[n] = { nsop: median(es.map((e) => e.nsop)), cpuop: median(es.map((e) => e.cpuop)) };
  }
  return out;
}
const data = new Map(names.map((t) => [t, new Map([...targets.get(t)].map(([k, v]) => [k, join(v)]))]));
const all = [...new Set(names.flatMap((t) => [...data.get(t).keys()]))].sort();
const mod = (f) => f.split('/')[0];
const x2 = (v) => v.toFixed(v < 0.01 ? 4 : 2);
const md = [];
const say = (...l) => md.push(...l);
const esc = (s) => s.replace(/\|/g, '\\|').replace(/\n/g, ' ');
const cut = (s, n) => (s.length > n ? `${s.slice(0, n - 3)}...` : s);

say(`# ${title}`, '');
say('| System | Machines | Processors | Rows | Rounds | Timed part |', '|---|---|---|---|---|---|');
for (const t of names) {
  const m = metas.filter((x) => x.target === t);
  const cpus = new Map();
  for (const x of m) cpus.set(x.cpu || 'not named', (cpus.get(x.cpu || 'not named') ?? 0) + 1);
  say(`| ${t} | ${m.length} | ${[...cpus].map(([k, v]) => `${v} x ${k}`).join(', ')} | ${data.get(t).size} | ${m[0].rounds} and more | about ${m[0].target_ms} ms |`);
}
say('', `Read ${metas.map((m) => m.date.slice(0, 16)).sort()[0]} UTC, commit ${[...new Set(metas.map((m) => m.commit?.slice(0, 9) ?? 'not named'))].join(', ')}, node ${[...new Set(metas.map((m) => m.node))].join(', ')}.`,
    'A ratio above 1.00 = ep9 does more operations in a second. T0/jitless and T1/sparkplug must be at or above 1.00 in every row; T1/node is for information.', '');

const stat = (t, p, rows) => {
  const v = rows.map((r) => data.get(t).get(r)?.pairs[p]).filter(Boolean);
  if (!v.length) return null;
  const low = v.filter((x) => x.ratio < 1);
  return { n: v.length, geo: geomean(v.map((x) => x.ratio)), min: Math.min(...v.map((x) => x.ratio)), below: low.length, sure: low.filter((x) => x.sure).length };
};
const cell = (s, info) => (s ? `${x2(s.geo)} / ${x2(s.min)}${info ? '' : ` / ${s.below}`}` : '-');
say('## The modules', '', 'Each cell: geometric mean / lowest row / number of rows below 1.00 (T1/node: mean / lowest).', '');
say(`| Module | Rows | Configurations | ${names.flatMap((t) => PAIRS.map((p) => `${p.toUpperCase().replace('SPARKPLUG', 'sparkplug').replace('JITLESS', 'jitless').replace('NODE', 'node')} ${t.replace('linux-', '')}`)).join(' | ')} | FAIL |`);
say(`|---|---|---|${names.flatMap(() => PAIRS.map(() => '---')).join('|')}|---|`);
const mods = [...new Set(all.map((n) => mod(n)))].sort();
const failed = (n) => names.some((t) => Object.keys(data.get(t).get(n)?.fail ?? {}).length);
const line = (label, rows, of) => say(`| ${label} | ${rows.length} | ${of} | ${names.flatMap((t) => PAIRS.map((p) => cell(stat(t, p, rows), p === 't1/node'))).join(' | ')} | ${rows.filter(failed).length} |`);
// What is left out is no configuration of the count: a file with no row at all, or the configurations that need a flag.
const measured = new Set(all.map(fileOf));
for (const e of left.values()) for (const n of e.names ?? []) if (all.includes(n)) e.names.delete(n);      // another machine read it
const count = (fs, rows) => `${rows.length} of ${fs.filter((f) => measured.has(f)).reduce((a, f) => a + files[f].of - (left.get(f)?.names?.size ?? 0), 0)}`;
for (const m of mods) line(m, all.filter((n) => mod(n) === m), count(Object.keys(files).filter((f) => mod(f) === m), all.filter((n) => mod(n) === m)));
line('**all**', all, count(Object.keys(files), all));

const list = (p) => all.map((n) => ({ n, v: names.map((t) => data.get(t).get(n)) })).filter(({ v }) => v.some((r) => r?.pairs[p]?.ratio < 1))
  .sort((a, b) => Math.min(...a.v.map((r) => r?.pairs[p]?.ratio ?? 9)) - Math.min(...b.v.map((r) => r?.pairs[p]?.ratio ?? 9)));
const show = (r, p) => {
  const q = r?.pairs[p];
  if (!q) return '-';
  return `${q.ratio < 1 ? `**${x2(q.ratio)}**` : x2(q.ratio)}${q.sure ? '' : '?'}${q.short ? ' s' : ''} (cpu ${x2(q.cpu)})`;
};
for (const p of GATE) {
  const l = list(p);
  const [a, b] = p.split('/');
  say('', `## Rows below 1.00, ${p}: ${l.length}`, '');
  if (!l.length) { say('None.'); continue; }
  say('`?` = the interval of the rounds has 1.00 in it. `s` = a timed part under 20 ms in one of the two engines. cpu = the same ratio in CPU time of the process: near 1.00 with a low ratio means that ep9 waits, not works.', '');
  say(`| Row | ${names.map((t) => `${t.replace('linux-', '')}`).join(' | ')} | ns/op ${a} | ns/op ${b} | T1/node |`, `|---|${names.map(() => '---').join('|')}|---|---|---|`);
  for (const { n, v } of l) {
    const r = v.find((x) => x?.engines[a] && x?.engines[b]);
    const f = (e) => (r?.engines[e] ? Math.round(r.engines[e].nsop).toLocaleString('en-US') : '-');
    say(`| ${esc(cut(n, 150))} | ${v.map((r1) => show(r1, p)).join(' | ')} | ${f(a)} | ${f(b)} | ${v.map((r1) => (r1?.pairs['t1/node'] ? `${x2(r1.pairs['t1/node'].ratio)}${r1.pairs['t1/node'].short ? ' s' : ''}` : '-')).join(' ')} |`);
  }
}

const groups = new Map();
const noRef = new Map();
const notRead = new Map();
for (const t of names) {
  for (const [n, r] of data.get(t)) {
    if (r.all) { notRead.set(n, r.all); continue; }
    for (const [e, why] of Object.entries(r.noRef)) noRef.set(n, { why, by: new Set([...(noRef.get(n)?.by ?? []), e]) });
    for (const [e, why] of Object.entries(r.fail)) {
      const k = why.replace(/[^\s'"(]*\/benchmark\//g, 'benchmark/').replace(/\d{5,}/g, 'N');
      const g = groups.get(k) ?? new Map();
      groups.set(k, g);
      g.set(n, new Set([...(g.get(n) ?? []), `${e.toUpperCase()} ${t.replace('linux-', '')}`]));
    }
  }
}
say('', `## FAIL in ep9: ${new Set([...groups.values()].flatMap((g) => [...g.keys()])).size} rows`, '');
if (groups.size) {
  say('| First line of the error | Rows |', '|---|---|');
  for (const [k, g] of [...groups].sort((a, b) => b[1].size - a[1].size)) {
    const where = new Set([...g.values()].flatMap((s) => [...s]));
    say(`| ${esc(cut(k, 200))} | ${g.size}: ${esc([...g.keys()].slice(0, 4).map((n) => cut(n, 90)).join('; '))}${g.size > 4 ? '; ...' : ''} (${[...where].sort().join(', ')}) |`);
  }
} else say('None.');
say('', `## No reference: ${noRef.size} rows where node itself fails`, '', 'The engines of node that fail are named; a pair with another engine of node can still have a ratio.', '');
for (const [n, { why, by }] of [...noRef].sort()) say(`- ${cut(n, 130)} (${[...by].join(', ')}): ${cut(why, 110)}`);
if (notRead.size) {
  say('', `## Not read: ${notRead.size} rows`, '');
  for (const [n, why] of [...notRead].sort()) say(`- ${cut(n, 130)}: ${cut(why, 110)}`);
}
const whole = [...left].filter(([f, e]) => !e.names || !measured.has(f)).sort();
const parts = [...left].filter(([f, e]) => e.names?.size && measured.has(f)).sort();
say('', `## Left out: ${whole.length} files${parts.length ? `, and ${parts.reduce((a, [, e]) => a + e.names.size, 0)} configurations of ${parts.length} files that have other rows` : ''}`, '');
for (const [f, e] of whole) say(`- ${f}: ${e.why}`);
for (const [f, e] of parts) say(`- ${f}, ${e.names.size} configurations: ${e.why}: ${cut([...e.names].sort().map((n) => n.slice(f.length + 1)).join('; '), 300)}`);
if (Object.keys(notMeasured).length) {
  say('', '## Folders that are not measured', '');
  for (const [f, why] of Object.entries(notMeasured)) say(`- ${f}: ${why}`);
}
console.log(md.join('\n'));

if (belowFile) {
  const again = all.filter((n) => names.some((t) => GATE.some((p) => { const q = data.get(t).get(n)?.pairs[p]; return q && (q.ratio < NEAR || !q.sure); })));
  writeFileSync(belowFile, JSON.stringify(again));
  console.error(`${again.length} of ${all.length} rows are under ${NEAR.toFixed(2)} or not clear: ${belowFile}`);
}
