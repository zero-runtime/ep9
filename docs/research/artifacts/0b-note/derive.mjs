// derive.mjs: the derived (D) tables of research 41 (the 0b note), made only from the copies in
// this directory. Run: node derive.mjs (node 22 or later). It writes derived/*.tsv and prints the
// numbers that the note cites. Read only on its inputs; no network.
// Sample counts: one sample is one cpu-clock tick (about 1 ms). FEW marks a share with under 50 samples.
import fs from 'node:fs';
import zlib from 'node:zlib';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const D = path.dirname(fileURLToPath(import.meta.url));
const rd = (p) => fs.readFileSync(path.join(D, p), 'utf8');
const tsv = (p) => rd(p).trim().split('\n').map((l) => l.split('\t'));
const pc = (x, n = 1) => (100 * x).toFixed(n);
const out = {};
const put = (name, head, rows) => {
  fs.mkdirSync(path.join(D, 'derived'), { recursive: true });
  fs.writeFileSync(path.join(D, 'derived', name), [head, ...rows].map((r) => r.map((c) => (c === '' ? '-' : c)).join('\t')).join('\n') + '\n');
};

// ---- inputs -------------------------------------------------------------------------------
const FEW = 50; // under this, a share is marked few (1 standard error is over 14% of the count)
const W16 = ['hash-map', 'proxy-vue', 'proxy-mobx', 'Air', 'FlightPlanner', 'ML', 'Sunspider', 'Basic',
  'mobx-startup', 'cdjs', 'Babylon', 'raytrace-private-class-fields', 'doxbee-promise', 'doxbee-async',
  'OfflineAssembler', 'multi-inspector-code-load'];
const THIN = ['mobx-startup', 'cdjs']; // under 7% of samples kept in both runs
const E11 = ['hash-map', 'proxy-vue', 'proxy-mobx', 'Air', 'FlightPlanner', 'ML', 'Sunspider', 'Basic',
  'mobx-startup', 'cdjs', 'Babylon']; // R35:83
const KB_PER_SAMPLE = 8.4; // a full dwarf,8192 profile holds 8.23-8.86 KB per sample (printed below)
const a0 = JSON.parse(rd('0a/read-0a.json')).jetstream['TL-138 jit'].per;
const areasOf = (run) => {
  const t = tsv(`run${run}/p12-areas.tsv`);
  const h = t[0];
  const m = {};
  for (const r of t.slice(1)) {
    const o = {};
    h.forEach((k, i) => { if (i >= 2 && !(k in o)) o[k] = Number(r[i]); });
    m[`${r[0]}.${r[1]}`] = o;
  }
  return { h, m };
};
const AR = { 1: areasOf(1), 2: areasOf(2) };
const NOT_AREA = new Set(['samples', 'handlers', 'prefixed', 'ldar_star_mov']);
const mb = (run, w) => Number((/perf data MB (\d+)/.exec(rd(`p12/run${run}/${w}.ep9.fold.log`)) || [0, 0])[1]);

// ---- the re-sort of the Cx methods --------------------------------------------------------
// fold-0b.mjs names the files abi/jobs.rs, strings.rs, collections.rs, regexp.rs and dense.rs in its area
// rules (ep9_vm::abi::jobs and so on), but the symbol of a Cx method (<ep9_vm::abi::Cx>::rec_get) holds no
// file name, so every one fell to the catch-all "vm-other". The names below are the Cx methods of those
// files at fa31a818 that are in the 16 self tables (M: git show, `fn <name>` in crates/ep9_vm/src/abi/).
const ABI = {
  'promise-async': ['jobs.rs', ['rec_get', 'perform_microtask_checkpoint', 'promise_reaction_job_in', 'settle',
    'add_reaction', 'enqueue', 'resolve_promise', 'new_promise_capability', 'new_promise', 'promise_resolve',
    'promise_resolve_thenable_job_in', 'perform_await', 'await_job']],
  string: ['strings.rs', ['push_code_units', 'search']],
  collections: ['collections.rs', ['collection', 'collection_set', 'collection_iterator_next']],
  regexp: ['regexp.rs', ['regexp_push_units']],
  array: ['dense.rs', ['scan_up']],
};
const cxName = (sym) => (/^<ep9_vm::abi::Cx>::(\w+)/.exec(sym) || [])[1];
const abiArea = (sym) => { const n = cxName(sym); return n && Object.keys(ABI).find((a) => ABI[a][1].includes(n)); };
const resorted = [];
const resort = (w, run, areas) => {
  const o = { ...areas };
  for (const r of tsv(`p12/run${run}/${w}.ep9.self.tsv`).slice(1)) {
    const to = r[2] === 'vm-other' && abiArea(r[3]);
    if (!to) continue;
    const s = Number(r[0]);
    o['vm-other'] -= s; o[to] = (o[to] || 0) + s;
    resorted.push([w, run, ABI[to][0], to, pc(s, 2), Math.round(s * areas.samples), r[3]]);
  }
  return o;
};

// ---- the re-sort of the d8 symbols --------------------------------------------------------
// The d8 rules of fold-0b.mjs have an area for these kinds, but not for these names. V8 runs Star0 to Star15 in
// one handler that it names ShortStar (V8 13.8.258.54 src/builtins/generate-bytecodes-builtins-list.cc:24-28,
// src/interpreter/interpreter-generator.cc:152-159), so the kit put d8's most used Star in t0-other and left it
// out of its Ldar/Star/Mov share (fold-0b.mjs:69, :268). run2/d8-missed.tsv holds the rows of these symbols from
// the 16 d8 self tables of run 2. Columns: the name, the area, and if it counts as Ldar/Star/Mov.
const D8_MISSED = [
  [/^Builtins_ShortStarHandler$/, 'move', true],
  [/^Builtins_Sta(Current)?ContextSlotNoCellHandler$/, 'move', false],
  [/^Builtins_ExtraWideHandler$/, 't0-prefix', false],
  [/^Builtins_SwitchOnSmiNoFeedbackHandler$/, 'branch', false],
  [/^Builtins_InterpreterPushUndefinedAndArgsThenCall$/, 'call', false],
  [/^v8::base::ieee754::/, 'number', false], // Math.tanh, exp, log: ep9_math:: is in number
];
const d8Rows = tsv('run2/d8-missed.tsv').slice(1);
const resortedD8 = [];
const resortD8 = (w, areas) => {
  const o = { ...areas };
  for (const [wl, share, , from, sym] of d8Rows) {
    if (wl !== w) continue;
    const [, to, star] = D8_MISSED.find(([re]) => re.test(sym));
    const s = Number(share);
    o[from] -= s; o[to] = (o[to] || 0) + s;
    if (star) o.ldar_star_mov += s;
    resortedD8.push([w, from, to, star ? 'yes' : 'no', pc(s, 2), Math.round(s * areas.samples), sym]);
  }
  return o;
};

// ---- profiles: samples kept, the run used, r, the CPU check -------------------------------
const P = {};
const perSample = [];
for (const w of W16) {
  const e = { 1: AR[1].m[`${w}.ep9`], 2: AR[2].m[`${w}.ep9`] };
  const kept = { 1: e[1].samples / (mb(1, w) * 1024 / KB_PER_SAMPLE), 2: e[2].samples / (mb(2, w) * 1024 / KB_PER_SAMPLE) };
  for (const run of [1, 2]) if (kept[run] > 0.9) perSample.push(mb(run, w) * 1024 / e[run].samples);
  const run = kept[2] < 0.8 && e[1].samples > e[2].samples ? 1 : 2; // the rule of the note, section 2
  const d8 = resortD8(w, AR[2].m[`${w}.d8`]); // run 1 d8 rows are invalid (d8 died at JetStreamDriver.js:352)
  const r = a0[w].median;
  const f = {};
  const eu = resort(w, run, e[run]);
  for (const k of new Set([...Object.keys(eu), ...Object.keys(d8)])) {
    if (NOT_AREA.has(k)) continue;
    f[k] = (eu[k] || 0) - (d8[k] || 0) * r; // the part of ep9 time lost in area k (sums to 1 - r)
  }
  P[w] = { e: eu, e1: e[1], e2: e[2], kept, run, d8, r, f, iqr: a0[w].iqrPct, void: a0[w].void };
}
out.kbPerSample = `${Math.min(...perSample).toFixed(2)}-${Math.max(...perSample).toFixed(2)}`;
put('profiles.tsv', ['workload', 'tl138_r', 'r_iqr_pct', 'r_void', 'ep9_run1_samples', 'run1_kept_pct',
  'ep9_run2_samples', 'run2_kept_pct', 'run_used', 'readable', 'd8_samples', 'cpu_d8_over_ep9',
  'ep9_handler_pct', 'd8_handler_pct', 'ep9_ldar_star_mov_pct', 'd8_ldar_star_mov_pct', 'ep9_prefixed_pct'],
W16.map((w) => { const p = P[w]; return [w, p.r.toFixed(4), p.iqr.toFixed(2), p.void, p.e1.samples, pc(p.kept[1]),
  p.e2.samples, pc(p.kept[2]), p.run, THIN.includes(w) ? 'no' : 'yes', p.d8.samples,
  (p.d8.samples / p.e.samples).toFixed(3), pc(p.e.handlers), pc(p.d8.handlers), pc(p.e.ldar_star_mov),
  pc(p.d8.ldar_star_mov), pc(p.e.prefixed)]; }));

const AREAS = [...new Set(W16.flatMap((w) => Object.keys(P[w].f)))].sort();
put('gap-f.tsv', ['workload', 'area', 'ep9_pct', 'd8_pct', 'f_pct'],
  W16.flatMap((w) => AREAS.map((a) => [w, a, pc(P[w].e[a] || 0, 2), pc(P[w].d8[a] || 0, 2), pc(P[w].f[a], 2)])));

// ---- area ranking: the win if ep9 matched d8 in one area ----------------------------------
const rank = (WS) => {
  const rows = AREAS.map((a) => {
    let lg = 0; let es = 0; let ds = 0; const per = [];
    for (const w of WS) {
      const p = P[w];
      const fc = Math.min(Math.max(0, p.f[a]), 1 - p.r); // f kept between 0 and 1 - r
      lg += Math.log(1 / (1 - fc)); es += p.e[a] || 0; ds += p.d8[a] || 0; per.push([w, fc, p.f[a]]);
    }
    per.sort((x, y) => y[1] - x[1]);
    return { a, g: Math.exp(lg / WS.length), g34: Math.exp(lg / 34), es: es / WS.length, ds: ds / WS.length,
      top: per.slice(0, 4).filter((x) => x[1] > 0.0005).map(([w, fc, fv]) => `${w} ${pc(fc)}${fv > fc + 1e-9 ? ` (raw ${pc(fv)})` : ''}`).join(', ') };
  }).sort((x, y) => y.g - x.g);
  let lg = 0; for (const w of WS) lg += Math.log(1 / P[w].r);
  return { rows, all: Math.exp(lg / WS.length), all34: Math.exp(lg / 34) };
};
const W14 = W16.filter((w) => !THIN.includes(w));
const W12 = W14.filter((w) => !['Air', 'multi-inspector-code-load'].includes(w));
const r14 = rank(W14); const r12 = rank(W12);
put('resort.tsv', ['workload', 'run', 'file', 'to_area', 'pct', 'samples', 'symbol'], resorted);
put('resort-d8.tsv', ['workload', 'from_area', 'to_area', 'ldar_star_mov', 'pct', 'samples', 'symbol'], resortedD8);
put('area-rank.tsv', ['rank14', 'area', 'g14', 'g34', 'mean_ep9_pct', 'mean_d8_pct', 'rank12', 'g12', 'largest_f'],
  r14.rows.map((x, i) => [i + 1, x.a, x.g.toFixed(4), x.g34.toFixed(4), pc(x.es), pc(x.ds),
    r12.rows.findIndex((y) => y.a === x.a) + 1, r12.rows.find((y) => y.a === x.a).g.toFixed(4), x.top]));
out.allGaps = `14: g14 ${r14.all.toFixed(4)} g34 ${r14.all34.toFixed(4)}; 12: g12 ${r12.all.toFixed(4)} g34 ${r12.all34.toFixed(4)}`;
// FlightPlanner's libc-mem and compile time is at load, outside the score (the note, 4.3)
const r13 = rank(W14.filter((w) => w !== 'FlightPlanner'));
const g34of = (rk, a) => rk.rows.find((x) => x.a === a).g34.toFixed(4);
out.noFP = ['libc-mem', 'compile'].map((a) => `${a} g34 ${g34of(r14, a)} -> ${g34of(r13, a)}`).join('; ');
const mean = (xs) => xs.reduce((x, y) => x + y, 0) / xs.length;
const callMean = `${pc(mean(W14.map((w) => P[w].e.call || 0)))} / ${pc(mean(W14.map((w) => P[w].d8.call || 0)))}`;
const callBelow = W14.filter((w) => (P[w].e.call || 0) < (P[w].d8.call || 0)).length;
const arithBelow = W14.filter((w) => (P[w].e.arith || 0) <= (P[w].d8.arith || 0)).length;
out.callArith = `call: ep9 share below d8 on ${callBelow} of 14, mean ep9 / d8 ${callMean}; arith: ep9 at or below d8 on ${arithBelow} of 14`;

// ---- self shares of named symbols (the run used) ------------------------------------------
const self = (w) => tsv(`p12/run${P[w].run}/${w}.ep9.self.tsv`).slice(1);
const symShare = (w, rx) => self(w).filter((x) => rx.test(x[3])).reduce((s, x) => s + Number(x[0]), 0);
// gain on the 34-workload list if a share s_w of each workload's CPU is cut by c (G cut)
const listGain = (shares, c) => { let lg = 0; for (const s of Object.values(shares)) if (s > 0) lg += Math.log(1 / (1 - c * s)); return Math.exp(lg / 34) - 1; };
const byWl = (rx, ws = W14) => Object.fromEntries(ws.map((w) => [w, symShare(w, rx)]));

const WEAK = ['Air', 'multi-inspector-code-load', 'FlightPlanner']; // the tail is cut, or the time is at load (2.1)
const cnt = (w, s) => { const n = Math.round(s * P[w].e.samples); return n < FEW ? `n ${n}, few` : `n ${n}`; };
const L = [];
const lever = (id, what, shares, note) => {
  const half = listGain(shares, 0.5); const full = listGain(shares, 1);
  const firm = Object.fromEntries(Object.entries(shares).filter(([w]) => !WEAK.includes(w)));
  const top = Object.entries(shares).filter(([, s]) => s >= 0.002).sort((x, y) => y[1] - x[1]).slice(0, 4)
    .map(([w, s]) => `${w} ${pc(s, 2)} (${cnt(w, s)})`).join(', ');
  L.push([id, what, pc(half, 2), pc(full, 2), pc(listGain(firm, 0.5), 2), top, note]);
};
lever('N0B-1', 'own_get_with + dict_find self, on the 5 profiled workloads whose miss path is over 75% dictionary (counters.tsv)', byWl(/props::own_get_with$|props::dict_find$/, ['ML', 'proxy-mobx', 'Babylon', 'OfflineAssembler', 'FlightPlanner']), 'these symbols also serve non-dictionary lookups; no usable mobx-startup or Box2D profile');
lever('N0B-2', 'Cx::rec_get self (doxbee pair)', byWl(/Cx>::rec_get$/), 'cause of the self time is G');
lever('N0B-3', 'record_pair_next::<76> self', byWl(/record_pair_next::<76>/), 'jit build');
lever('N0B-4', 'TypeOf_cold + type_of self', byWl(/TypeOf_cold|ops_misc::type_of$/), '');
lever('N0B-5', 'LdaGlobal handler self', byWl(/__LdaGlobal$/), 'hit path; misses <= 0.20%');
lever('N0B-6', 'numeric_op + BitwiseAnd_cold + binary self', byWl(/conv::numeric_op$|BitwiseAnd_cold$|ops_misc::binary$/), '');
lever('F8', 'Wide, ExtraWide handlers and bodies + interp::scaled self', byWl(/__(Wide|ExtraWide)(_cold)?$|interp::scaled::/), 'R35 +0.20 rests on crypto and js-tokens, not profiled in 0b');
const ACC = /slow::property::get_named$|__GetNamedProperty(Star)?_cold$|ic::cold_load$|accessor::call_getter$/;
lever('accessor', 'get_named + GetNamedProperty(Star)_cold + cold_load + call_getter self, the 4 workloads of 5.2', byWl(ACC, ['raytrace-private-class-fields', 'Air', 'hash-map', 'OfflineAssembler']), 'off raytrace-private the same symbols serve other misses; 4 workloads only, so not a bound for the list');
lever('accessor-14', 'the same symbols, all 14 readable profiles', byWl(ACC), 'mobx-startup and UniPoker have no readable profile');
lever('E9', 'atoms::intern_slow self', byWl(/atoms::intern_slow$/), 'likely the walk of the C1 cause (G)');
// F7: halve ep9's Ldar/Star/Mov share where it is above d8's
const lsm = Object.fromEntries(W14.filter((w) => P[w].e.ldar_star_mov > P[w].d8.ldar_star_mov).map((w) => [w, P[w].e.ldar_star_mov]));
lever('F7', 'Ldar/Star/Mov handler self, where ep9 > d8', lsm, `${Object.keys(lsm).length} workloads; d8 with ShortStar`);
out.lsm = Object.keys(lsm).map((w) => `${w} ${pc(P[w].e.ldar_star_mov)}/${pc(P[w].d8.ldar_star_mov)} (${Math.round(P[w].d8.ldar_star_mov * P[w].d8.samples)} d8 samples)`).join(', ');
// F1: decommit inclusive, and the kernel time under alloc_slow (folded stacks)
const incl = (w, rx) => tsv(`p12/run${P[w].run}/${w}.ep9.incl.tsv`).slice(1).filter((x) => rx.test(x[2])).reduce((s, x) => s + Number(x[0]), 0);
const stacks = (w, run) => zlib.gunzipSync(fs.readFileSync(path.join(D, `p12/run${run}/${w}.ep9.folded.txt.gz`))).toString()
  .split('\n').map((l) => /^(.*) (\d+)$/.exec(l)).filter(Boolean).map((m) => ({ st: m[1].split(';'), p: Number(m[2]) }));
const kernelUnderAlloc = (w) => {
  let tot = 0; let k = 0; let mm = 0; let heapUnres = 0; let unres = 0; let rg = 0; let rgBare = 0;
  for (const { st, p } of stacks(w, 2)) {
    tot += p;
    const leaf = st[st.length - 1];
    if (/Cx>::rec_get$/.test(leaf)) { rg += p; if (st.length === 2) rgBare += p; } // comm;leaf only
    if (leaf !== '[unknown]') continue;
    unres += p;
    if (st.some((s) => /Heap>::alloc_slow/.test(s))) k += p;
    const known = [...st].reverse().find((s) => s !== '[unknown]');
    if (known === '__mmap') mm += p;
    if (known && /ep9_heap::|__mmap|__munmap|__mprotect|__memset|ep9_platform/.test(known)) heapUnres += p;
  }
  return { k: k / tot, mm: mm / tot, heapOfUnres: heapUnres / unres, rgBare: rgBare / rg };
};
// GC by thread: the kit's gc rule on the leaf; the isolate thread is the first column of the stack
const GC = /ep9_heap::|ep9_vm::gc|::gc::|::sweep|::mark_/; const NOGC = /__rust_(de|re)?alloc|__rdl_|alloc::alloc::|^mi_|mimalloc/;
put('gc-threads.tsv', ['workload', 'run', 'samples', 'gc_pct_all_threads', 'isolate_samples', 'isolate_gc_samples',
  'isolate_gc_pct_of_isolate', 'helper_gc_samples', 'isolate_kernel_samples', 'sweep_page_with_all', 'sweep_page_with_isolate'],
[['doxbee-promise', 2], ['doxbee-async', 2], ['OfflineAssembler', 1], ['FlightPlanner', 1]].map(([w, run]) => {
  let tot = 0; let iso = 0; let ig = 0; let hg = 0; let ik = 0; let sa = 0; let si = 0;
  for (const { st, p } of stacks(w, run)) {
    const leaf = st[st.length - 1]; const isGc = GC.test(leaf) && !NOGC.test(leaf);
    tot += p;
    if (/sweep_page_with/.test(leaf)) { sa += p; if (st[0] === 'ep9-isolate') si += p; }
    if (st[0] === 'ep9-isolate') { iso += p; if (isGc) ig += p; if (leaf === '[unknown]') ik += p; } else if (isGc) hg += p;
  }
  const one = tot / P[w].e.samples; const n = (x) => Math.round(x / one);
  return [w, run, n(tot), pc((ig + hg) / tot, 2), n(iso), n(ig), pc(ig / iso, 2), n(hg), n(ik), n(sa), n(si)];
}));
const dx = ['doxbee-promise', 'doxbee-async'];
const dec = Object.fromEntries(dx.map((w) => [w, incl(w, /Reservation>::decommit$/)]));
const ker = Object.fromEntries(dx.map((w) => [w, kernelUnderAlloc(w)]));
const f1lo = listGain(dec, 1); const f1hi = listGain(Object.fromEntries(dx.map((w) => [w, dec[w] + ker[w].k])), 1);
L.push(['F1', 'decommit (incl) .. + kernel time under alloc_slow', pc(f1lo, 2), pc(f1hi, 2), '-',
  dx.map((w) => `${w} ${pc(dec[w], 2)} (${cnt(w, dec[w])}) + ${pc(ker[w].k, 2)} (${cnt(w, ker[w].k)})`).join(', '), 'low = decommit only, high = both, cut 1']);
out.unresHeap = dx.map((w) => `${w} ${pc(ker[w].heapOfUnres)}% of unresolved under heap/mmap/memset; kernel under __mmap ${pc(ker[w].mm)}%; rec_get samples with no caller frame ${pc(ker[w].rgBare)}%`).join('; ');
// C11 and C1 against R35's factors (M: R35:371, :378)
const r35c11 = { 'regexp-octane': 1.36, 'js-tokens': 1.24, OfflineAssembler: 1.18, UniPoker: 1.08, validatorjs: 1.05 };
const g = (fs_) => Math.exp(Object.values(fs_).reduce((s, x) => s + Math.log(x), 0) / 34) - 1;
const oaEngLo = symShare('OfflineAssembler', /^<regress::/); // the RX0 engine, self
const oaEngHi = oaEngLo + symShare('OfflineAssembler', /^ep9_vm::regexp::exec$/); // + the inlined caller (G)
const c11 = (s) => g({ ...r35c11, OfflineAssembler: 1 / (1 - 0.5 * s) });
L.push(['C11', 'RX0 engine self on OfflineAssembler, halved (R35 G); others R35', pc(c11(oaEngLo), 2), pc(c11(oaEngHi), 2), '-',
  `OfflineAssembler ${pc(oaEngLo, 2)} .. ${pc(oaEngHi, 2)}`, `R35 ${pc(g(r35c11), 2)}`]);
const newRx = incl('OfflineAssembler', /regexp::new_regexp$/);
L.push(['C1', 'new_regexp (incl) on OfflineAssembler, all of it; validatorjs x1.02 (R35)', '-',
  pc(g({ OfflineAssembler: 1 / (1 - newRx), validatorjs: 1.02 }), 2), '-', `OfflineAssembler ${pc(newRx, 2)}`, 'a bound']);
// E8: the public twin against the private one, both against d8 c4 (0a)
const e8 = a0['raytrace-public-class-fields'].median / a0['raytrace-private-class-fields'].median;
L.push(['E8', 'raytrace-private to its public twin (TL-138)', '-', pc(Math.exp(Math.log(e8) / 34) - 1, 2), '-', `x${e8.toFixed(3)}`, 'a bound']);

// ---- part 5: the no-Proxy run ------------------------------------------------------------
const p5 = JSON.parse(rd('run1/sum-0b.json')).parts.p5.rows;
const med = (a) => [...a].sort((x, y) => x - y)[1];
const W34 = Object.keys(p5);
const gm = (a) => Math.exp(a.reduce((s, x) => s + Math.log(x), 0) / a.length);
const mv = (w) => med(p5[w].ep9_noproxy) / med(p5[w].ep9_proxy);
const rp = (w) => med(p5[w].ep9_proxy) / med(p5[w].node_proxy);
const rn = (w) => med(p5[w].ep9_noproxy) / med(p5[w].node_noproxy);
put('p5-moves.tsv', ['workload', 'moved', 'ep9_move_pct', 'node_move_pct', 'ep9_over_node_proxy', 'ep9_over_node_noproxy',
  'tl138_now', 'tl138_if_move'], W34.map((w) => [w, p5[w].moved ? 'MOVED' : '-', pc(mv(w) - 1), pc(p5[w].node_move),
  rp(w).toFixed(3), rn(w).toFixed(3), a0[w].median.toFixed(3), (a0[w].median * mv(w)).toFixed(3)]));
const med34 = (a) => { const b = [...a].sort((x, y) => x - y); const n = b.length; return (b[(n - 1) >> 1] + b[n >> 1]) / 2; };
const spread = (w) => Math.max(...['ep9_proxy', 'ep9_noproxy'].map((k) => (Math.max(...p5[w][k]) - Math.min(...p5[w][k])) / med(p5[w][k])));
const listMove = gm(W34.map(mv)) - 1;
const mov12 = Math.exp(W34.filter((w) => p5[w].moved).reduce((s, w) => s + Math.log(mv(w)), 0) / 34) - 1;
L.push(['E1', 'the no-Proxy move of the 12 MOVED workloads (all 34 in the note)', '-', pc(mov12, 2), '-', 'ML +40.1, hash-map +39.4, ai-astar +36.7', `all 34 ${pc(listMove, 2)}`]);
const bound = (rat, ws) => { const all = gm(ws.map(rat)); const set = gm(ws.map((w) => (E11.includes(w) ? Math.max(1, rat(w)) : rat(w)))); return set / all - 1; };
const tl = (w) => a0[w].median;
out.p5 = [
  `ep9 list ${gm(W34.map((w) => med(p5[w].ep9_proxy))).toFixed(2)} -> ${gm(W34.map((w) => med(p5[w].ep9_noproxy))).toFixed(2)} (${pc(listMove, 2)}%); node ${pc(gm(W34.map((w) => med(p5[w].node_noproxy) / med(p5[w].node_proxy))) - 1, 2)}%`,
  `ep9/node ${gm(W34.map(rp)).toFixed(4)} -> ${gm(W34.map(rn)).toFixed(4)}; below node ${W34.filter((w) => rp(w) < 1).length} -> ${W34.filter((w) => rn(w) < 1).length}`,
  `12 movers on the list +${pc(mov12, 2)}%; the 22 others as a group x${gm(W34.filter((w) => !p5[w].moved).map(mv)).toFixed(4)}`,
  `TL-138 gm of medians ${gm(W34.map(tl)).toFixed(4)} -> x12 ${gm(W34.map((w) => tl(w) * (p5[w].moved ? mv(w) : 1))).toFixed(4)}, x34 ${gm(W34.map((w) => tl(w) * mv(w))).toFixed(4)}`,
  `11-workload bound: vs node ${pc(bound(rp, W34), 2)}% -> ${pc(bound(rn, W34), 2)}%; vs d8 c4 ${pc(bound(tl, W34), 2)}% -> ${pc(bound((w) => tl(w) * (p5[w].moved ? mv(w) : 1), W34), 2)}% (12 moves)`,
  `ep9 spread (range / median, the larger variant): median ${pc(med34(W34.map(spread)))}%, max ${pc(Math.max(...W34.map(spread)))}%; node |move| median ${pc(med34(W34.map((w) => Math.abs(p5[w].node_move))), 2)}%`,
  `disjoint ${W34.filter((w) => p5[w].disjoint).length} of 34; node |move| max ${pc(Math.max(...W34.map((w) => Math.abs(p5[w].node_move))))}%`,
].join('\n  ');
put('levers.tsv', ['lever', 'what is cut', 'list_gain_pct_cut_half', 'list_gain_pct_cut_all', 'cut_half_no_weak_profiles', 'shares (self unless named; n = samples)', 'note'], L);

// ---- parts 3 and 4: the counters ---------------------------------------------------------
const ic = tsv('run1/p3-ic.tsv'); const ih = ic[0];
const C = ic.slice(1).map((r) => Object.fromEntries(ih.map((k, i) => [k, i === 0 ? r[i] : Number(r[i]) || 0])));
const sum = (r, ks) => ks.reduce((s, k) => s + (r[k] || 0), 0);
const causes = ['add-limit', 'attr', 'born', 'delete', 'elements', 'other', 'prevent-ext', 'set-proto'];
let T = { loads: 0, ins: 0, ref: 0, mp: 0, dict: 0, grow: 0 };
put('counters.tsv', ['workload', 'named_loads', 'mega_probes', 'mega_probe_pct', 'stub_load_hit_pct', 'load_misses',
  'load_inserts', 'all_inserts', 'refills', 'store_probes', 'store_hit_pct', 'miss_path', 'dict_visits', 'dict_pct',
  'cold_answers_low', 'named_stores', 'grow_adds', 'global_loads', 'global_misses'], C.map((r) => {
  const loads = r['ic.load.hit'] + r['ic.load.miss'];
  const pr = r['ic.stub-cache-load.hit'] + r['ic.stub-cache-load.miss'];
  const ins = sum(r, ['s1.stub-cache.insert.load', 's1.stub-cache.insert.store', 's1.stub-cache.insert.define']);
  const ref = sum(r, ['s1.stub-cache.refill.load', 's1.stub-cache.refill.store', 's1.stub-cache.refill.define']);
  const sp = r['ic.stub-cache-store.hit'] + r['ic.stub-cache-store.miss'];
  const mp = r['s1.miss-path.all']; const dict = sum(r, causes.map((c) => `s1.slow-visit.${c}`));
  const cold = Math.max(0, r['ic.load.miss'] - r['ic.load.no-vector'] - mp);
  const st = r['ic.store.hit'] + r['ic.store.miss'];
  T = { loads: T.loads + loads, ins: T.ins + ins, ref: T.ref + ref, mp: T.mp + mp, dict: T.dict + dict, grow: T.grow + r['ic.store.grow'] };
  return [r.workload, loads, pr, pc(pr / loads, 2), pr ? pc(r['ic.stub-cache-load.hit'] / pr, 2) : '-', r['ic.stub-cache-load.miss'],
    r['s1.stub-cache.insert.load'], ins, ref, sp, sp ? pc(r['ic.stub-cache-store.hit'] / sp, 2) : '-', mp, dict,
    mp ? pc(dict / mp, 1) : '-', cold, st, r['ic.store.grow'], r['ic.load-global.hit'] + r['ic.load-global.miss'], r['ic.load-global.miss']];
}));
out.counters = `named loads ${T.loads}; inserts ${T.ins}; refills ${T.ref} (${pc(T.ref / T.loads, 4)}% of loads); dict ${T.dict} of ${T.mp} miss-path visits (${pc(T.dict / T.mp)}%); grow ${T.grow}`;

// ---- the cut tail: the same workload, a short and a long copy -----------------------------
const START = ['unresolved', 'libc-mem', 'libc']; // kernel, memcpy and libc: the kinds of the process start
put('tail-loss.tsv', ['workload', 'run', 'kept_pct', 'samples', 'kernel_libc_samples', 'all_other_samples'],
  ['hash-map', 'OfflineAssembler', 'Basic', 'Air'].flatMap((w) => [1, 2].map((run) => {
    const a = AR[run].m[`${w}.ep9`]; const st = START.reduce((x, k) => x + (a[k] || 0), 0);
    return [w, run, pc(P[w].kept[run]), a.samples, Math.round(st * a.samples), Math.round((1 - st) * a.samples)];
  })));
const thr = (run) => Object.fromEntries(tsv(`p12/run${run}/FlightPlanner.ep9.threads.tsv`).slice(1).map((r) => [r[0], Number(r[1])]));
out.fp = [1, 2].map((run) => {
  const a = P.FlightPlanner[`e${run}`]; const full = mb(run, 'FlightPlanner') * 1024 / KB_PER_SAMPLE; const iso = thr(run)['ep9-isolate'] * a.samples;
  return `R${run} ${a.samples} of about ${Math.round(full)}; isolate thread ${Math.round(iso)} + lost ${Math.round(full - a.samples)} = ${Math.round(iso + full - a.samples)}; libc-mem ${Math.round(a['libc-mem'] * a.samples)} = ${pc(a['libc-mem'] * a.samples / full)}% and compile ${pc(a.compile * a.samples / full)}% of the full count`;
}).join('; ');

// ---- the cited symbols, with their sample counts --------------------------------------------
const MAKE = /object::(alloc_with_shape|new_\w+)$|shape::(root_shape_for_kind|cached_function_shape)$/; // object creation
const CITE = [ // workload, what, self rule or null, inclusive rule or null
  ['FlightPlanner', 'slice_contains (incl)', null, /slice_contains/], ['FlightPlanner', '__memcmp_evex_movbe', /^__memcmp_evex_movbe$/],
  ['doxbee-promise', 'Cx methods of abi/jobs.rs', 'jobs.rs'], ['doxbee-async', 'Cx methods of abi/jobs.rs', 'jobs.rs'],
  ...dx.flatMap((w) => [[w, 'rec_get', /Cx>::rec_get$/], [w, 'perform_microtask_checkpoint', /Cx>::perform_microtask_checkpoint$/],
    [w, 'promise_resolve (incl)', null, /Cx>::promise_resolve::/], [w, 'promise_resolve_thenable_job_in (incl)', null, /promise_resolve_thenable_job_in$/],
    [w, 'alloc_slow (incl)', null, /Heap>::alloc_slow$/], [w, 'decommit (incl)', null, /Reservation>::decommit$/], [w, '__mmap (incl)', null, /^__mmap$/],
    [w, 'alloc_with_shape (incl)', null, /object::alloc_with_shape$/], [w, 'new_slot_object (incl)', null, /object::new_slot_object$/],
    [w, 'new_slot_object', /object::new_slot_object$/], [w, 'memset', /^__memset/], [w, 'mark symbols (Tracer, parallel::run, drain)', /heap::trace::Tracer|parallel::(run|drain)/],
    [w, 'sweep_page_with', /sweep_page_with/], [w, 'new_function', /object::new_function$/], [w, 'Cx::call + its call_with', /abi::Cx>::call/], [w, 'intern_slow', /atoms::intern_slow$/],
    [w, 'object creation symbols', MAKE], [w, 'slot_set', /object::slot_set(\.\d+)?$/]]),
  ['doxbee-async', 'resume_generator + run_resumed', /resume_generator$|run_resumed/],
  ['raytrace-private-class-fields', 'own_get', /props::own_get$/], ['raytrace-private-class-fields', 'prop', /slow::property::prop$/],
  ['raytrace-private-class-fields', 'GetKeyedProperty_cold', /__GetKeyedProperty_cold$/], ['raytrace-private-class-fields', 'lookup_with', /shape::lookup_with$/],
  ['raytrace-private-class-fields', 'the 4 read symbols', /props::own_get$|slow::property::prop$|__GetKeyedProperty_cold$|shape::lookup_with$/],
  ['raytrace-private-class-fields', 'the write side', /props::own_replace$|props::own_add$|DefineKeyedOwnPropertyInLiteral_cold$|__SetKeyedProperty_cold$/],
  ...['raytrace-private-class-fields', 'Air', 'hash-map', 'OfflineAssembler'].map((w) => [w, 'accessor answers, 5 symbols', /slow::property::get_named$|__GetNamedProperty(Star)?_cold$|ic::cold_load$|accessor::call_getter$/]),
  ...['Air', 'hash-map', 'proxy-vue', 'Babylon'].map((w) => [w, 'record_pair_next::<76>', /record_pair_next::<76>/]),
  ...['Air', 'Sunspider', 'raytrace-private-class-fields', 'proxy-vue'].map((w) => [w, 'LdaGlobal', /__LdaGlobal$/]),
  ...['Air', 'OfflineAssembler', 'Babylon'].map((w) => [w, 'Wide, ExtraWide and scaled', /__(Wide|ExtraWide)(_cold)?$|interp::scaled::/]),
  ['Air', 'Wide_cold', /__Wide_cold$/], ['Air', 'sweep_page_with', /sweep_page_with/], ['proxy-mobx', 'sweep_page_with', /sweep_page_with/], ['OfflineAssembler', 'sweep_page_with', /sweep_page_with/],
  ...['hash-map', 'proxy-vue'].map((w) => [w, 'TypeOf_cold + type_of', /TypeOf_cold|ops_misc::type_of$/]),
  ...['hash-map', 'ML', 'Babylon'].flatMap((w) => [[w, 'intern_slow', /atoms::intern_slow$/], [w, 'sip13_word', /sip13_word$/]]),
  ['Babylon', 'equals_text', /equals_text/], ['Babylon', 'string equals', /string::equals$/],
  ['Sunspider', 'numeric_op', /conv::numeric_op$/], ['Sunspider', 'BitwiseAnd_cold', /BitwiseAnd_cold$/], ['Sunspider', 'binary', /ops_misc::binary$/],
  ['OfflineAssembler', 'regexp::exec', /^ep9_vm::regexp::exec$/], ['OfflineAssembler', 'the regress engine', /^<regress::/], ['OfflineAssembler', 'new_regexp', /regexp::new_regexp$/],
  ['OfflineAssembler', 'new_regexp (incl)', null, /regexp::new_regexp$/], ['OfflineAssembler', 'flags_of + proto_value', /symbols::flags_of$|regexp::proto_value$/],
  ['OfflineAssembler', 'match_ + builtin_match', /regexp::symbols::match_$|builtin_match$/], ['OfflineAssembler', 'result_array', /result_array/],
  ['ML', 'set_named_miss (incl)', null, /set_named_miss/],
  ...['ML', 'proxy-mobx', 'Babylon', 'OfflineAssembler', 'FlightPlanner'].map((w) => [w, 'own_get_with + dict_find', /props::own_get_with$|props::dict_find$/]),
  ...['proxy-vue', 'proxy-mobx'].flatMap((w) => [[w, 'ep9_vm::proxy and reflect symbols', /ep9_vm::proxy|ep9_builtins::reflect/], [w, 'get_with_receiver', /property::get_with_receiver$/], [w, 'generic get, exotic, proxy and reflect symbols', /property::get_with_receiver$|ep9_vm::exotic::|ep9_vm::proxy|ep9_builtins::reflect/]]),
  ['proxy-vue', 'ordered_table and string hash symbols', /ep9_vm::ordered_table::|ep9_vm::string::(hash$|JsStr>::hash_field$)|JsStr>::hash_field$/],
];
const cxFile = (w, file) => resorted.filter((r) => r[0] === w && r[2] === file).reduce((x, r) => x + r[5], 0) / P[w].e.samples;
const cited = CITE.map(([w, what, sx, ix]) => {
  const sh = typeof sx === 'string' ? cxFile(w, sx) : sx ? symShare(w, sx) : incl(w, ix);
  const n = Math.round(sh * P[w].e.samples);
  return [w, what, pc(sh, 2), n, P[w].e.samples, n < FEW ? 'few' : '-'];
});
put('cited.tsv', ['workload', 'symbols', 'pct', 'samples', 'of', 'few'], cited);
// the property area of the doxbee pair: how much is object creation (4.3); the area of a leaf is that of self.tsv
out.make = dx.map((w) => {
  const area = new Map(self(w).map((r) => [r[3], r[2]]));
  const one = stacks(w, 2).reduce((x, { p }) => x + p, 0) / P[w].e.samples;
  let under = 0; let bare = 0; let aw = 0; let awKernel = 0; let awProp = 0; let ss = 0; let ssPromise = 0;
  for (const { st, p } of stacks(w, 2)) { // st = thread;frames..;leaf
    const leaf = st[st.length - 1]; const isProp = area.get(leaf) === 'property';
    if (st.slice(1).some((s) => /object::alloc_with_shape$/.test(s))) { aw += p; if (leaf === '[unknown]') awKernel += p; if (isProp) awProp += p; }
    const by = st.length > 2 ? st[st.length - 2] : '[unknown]';
    if (/object::slot_set(\.\d+)?$/.test(leaf) && by !== '[unknown]') { ss += p; if (/Cx>::(add_reaction|settle)$/.test(by)) ssPromise += p; }
    if (!isProp || MAKE.test(leaf)) continue;
    if (st.slice(1).some((s) => MAKE.test(s))) under += p; else if (st.length === 2) bare += p;
  }
  const n = (x) => Math.round(x / one); const mk = symShare(w, MAKE); const pr = P[w].e.property;
  return `${w}: object creation ${Math.round(mk * P[w].e.samples)} of the ${Math.round(pr * P[w].e.samples)} property samples = ${pc(mk / pr)}%; other property samples under a creator ${n(under)}, with no caller frame ${n(bare)}; under alloc_with_shape ${n(aw)}: kernel ${n(awKernel)}, property ${n(awProp)}; slot_set with a known caller ${n(ss)}, of it add_reaction + settle ${n(ssPromise)}`;
}).join('\n  ');
out.jobs = dx.map((w) => `${w} ${Math.round(cxFile(w, 'jobs.rs') * P[w].e.samples)} of ${Math.round(P[w].e['promise-async'] * P[w].e.samples)}`).join(', ');
// the C1 walk symbols (3.3)
const GATED = /__SetKeyedProperty_cold$|property::array_store$|push_with_set|property::find_index$|property::set_with_receiver$/;
const WALK = /ep9_vm::property::set$|property::define_on_receiver$|exotic::own_attrs$/;
out.walk = ['ML', 'hash-map', 'Sunspider', 'Babylon'].map((w) => { const a = symShare(w, GATED); const b = a + symShare(w, WALK);
  return `${w} ${pc(a, 2)} (${cnt(w, a)}) -> ${pc(b, 2)} (${cnt(w, b)}), cut ${pc(1 - 1 / mv(w))}`; }).join('; ');

// ---- R40 W1-2: what T1 can reach ----------------------------------------------------------------
// handlers = the bytecode handlers with their cold bodies, and the handler tails in interp::dsl, ops, scaled, run;
// ic = the get, set, shape and IC helpers behind them (object creation is in memory);
// call = the call and frame helpers; memory = GC, allocation, object creation and kernel time
const bucket = (area, sym) => {
  if (/^ep9h__/.test(sym) || /ep9_vm::interp::(dsl|ops|scaled|run|tails)\b/.test(sym)) return 'handlers';
  if (MAKE.test(sym) || ['gc', 'alloc', 'unresolved'].includes(area)) return 'memory';
  if (area === 'property' && !/ep9_builtins::/.test(sym)) return 'ic';
  if (area === 'call' && !/ep9_builtins::|abi::Cx>/.test(sym)) return 'call';
  if (area === 'compile' || area === 'regexp') return area;
  if (area === 'libc' || area === 'libc-mem') return 'libc';
  return 'builtins'; // string, array, number, collections, promise jobs, proxy, JSON, and the other runtime code
};
const BK = ['handlers', 'ic', 'call', 'builtins', 'memory', 'compile', 'regexp', 'libc'];
const R40 = { 'first-inspector-code-load': 'N', 'multi-inspector-code-load': 'N', 'doxbee-promise': 'N', 'octane-code-load': 'N', 'regexp-octane': 'N',
  'doxbee-async': 'W1-16', OfflineAssembler: 'N', validatorjs: 'N', 'js-tokens': 'N', Basic: 'Y', 'mobx-startup': 'P', UniPoker: 'Y',
  'raytrace-private-class-fields': 'Y', Sunspider: 'Y', Air: 'Y', 'ai-astar': 'Y', 'json-stringify-inspector': 'N', 'proxy-mobx': 'P', FlightPlanner: 'Y',
  'hash-map': 'Y', 'proxy-vue': 'P', cdjs: 'Y', ML: 'Y', Babylon: 'Y', 'json-parse-inspector': 'N' }; // R40 section 4.3; the 9 faster rows: Y (R40 4.2)
const T1 = {};
for (const w of W14) {
  const b = Object.fromEntries(BK.map((k) => [k, 0]));
  for (const r of self(w)) b[bucket(r[2] === 'vm-other' ? (abiArea(r[3]) || r[2]) : r[2], r[3])] += Number(r[0]);
  T1[w] = b;
}
put('t1-reach.tsv', ['workload', 'tl138_r', 'samples', ...BK.map((k) => `${k}_pct`), 'under_0.01pct_symbols', 'handlers_ic_pct', 'handlers_ic_call_pct', 'r40_t1_cell'],
  Object.keys(a0).sort((x, y) => a0[x].median - a0[y].median).map((w) => { const b = T1[w];
    return [w, a0[w].median.toFixed(3), b ? P[w].e.samples : THIN.includes(w) ? `${P[w].e.samples} (not readable)` : 'no profile', ...(b ? [...BK.map((k) => pc(b[k])),
      pc(1 - BK.reduce((x, k) => x + b[k], 0)), pc(b.handlers + b.ic), pc(b.handlers + b.ic + b.call)] : Array(11).fill('-')), R40[w] || 'Y']; }));

// ---- R39 c3: the part of the gap with a named cause, the 11 no-cause workloads -----------------
const NAMED = { // named handler or runtime causes of sections 5-8, self symbols (FlightPlanner's key check is at load: left out)
  all: /props::own_get_with$|props::dict_find$|record_pair_next::<76>|TypeOf_cold|ops_misc::type_of$|__LdaGlobal$|conv::numeric_op$|BitwiseAnd_cold$|ops_misc::binary$|__(Wide|ExtraWide)(_cold)?$|interp::scaled::|ep9_vm::proxy|ep9_builtins::reflect|atoms::intern_slow$/,
};
put('c3.tsv', ['workload', 'gap_pct_of_ep9_time', 'c1_time_cut_pct', 'named_self_pct', 'named_samples', 'c3_low_pct', 'c3_high_pct', 'c3_under_50'],
  E11.map((w) => {
    const gap = 1 - a0[w].median; const c1 = p5[w].moved ? 1 - 1 / mv(w) : 0;
    const read = W14.includes(w); const nm = read ? symShare(w, NAMED.all) : 0;
    const lo = Math.min(1, (c1 + nm / 2) / gap); const hi = Math.min(1, (c1 + nm) / gap);
    return [w, pc(gap), pc(c1), read ? pc(nm, 2) : '-', read ? Math.round(nm * P[w].e.samples) : '-', pc(lo, 0), read ? pc(hi, 0) : '-', !read ? 'not read' : hi < 0.5 ? 'yes' : lo < 0.5 ? 'open' : 'no'];
  }));

// ---- the rows of the note's table 4.1 (a share with under FEW samples gets a star) --------------
const SHOW = { 'hash-map': 'property call t0-other move string', 'proxy-vue': 'property call move', 'proxy-mobx': 'property call move',
  Air: 'property t0-other global compare', FlightPlanner: 'libc-mem compile property call regexp', ML: 'property call string arith', Sunspider: 'property arith number regexp',
  Basic: 'property call string collections', Babylon: 'property call string', 'raytrace-private-class-fields': 'property call arith',
  'doxbee-promise': 'gc promise-async unresolved property call', 'doxbee-async': 'unresolved promise-async gc property call', OfflineAssembler: 'regexp property gc',
  'multi-inspector-code-load': 'unresolved alloc compile' };
const star = (sh, n) => `${pc(sh)}${sh * n < FEW ? '*' : ''}`;
out.t41 = W14.map((w) => { const p = P[w];
  const top = Object.entries(p.f).sort((x, y) => y[1] - x[1]).slice(0, 4).filter(([, v]) => v >= 0.02).map(([k, v]) => `${k} ${pc(v)}${(p.e[k] || 0) * p.e.samples < FEW ? '*' : ''}`).join(', ');
  return `| ${w} | ${p.r.toFixed(3)} | ${p.e.samples} R${p.run} ${pc(p.kept[p.run], 0)}% | ${p.d8.samples} | ${SHOW[w].split(' ').map((k) => `${k} ${star(p.e[k] || 0, p.e.samples)}/${star(p.d8[k] || 0, p.d8.samples)}`).join(', ')} | ${top} |`; }).join('\n');

// ---- print -------------------------------------------------------------------------------
console.log(`KB per sample in full profiles: ${out.kbPerSample}`);
for (const w of W16) {
  const p = P[w]; const top = (o) => Object.entries(o).filter(([k]) => !NOT_AREA.has(k)).sort((x, y) => y[1] - x[1]).slice(0, 4).map(([k, v]) => `${k} ${pc(v)}`).join(', ');
  console.log(`${w}: r ${p.r.toFixed(3)} run ${p.run} n ${p.e.samples} kept ${pc(p.kept[p.run])}% d8 n ${p.d8.samples} cpu ${(p.d8.samples / p.e.samples).toFixed(3)}\n  ep9 ${top(p.e)}\n  d8  ${top(p.d8)}\n  f   ${top(p.f)}`);
}
console.log(`all gaps closed: ${out.allGaps}\n${out.callArith}`);
r14.rows.slice(0, 12).forEach((x, i) => console.log(`${i + 1} ${x.a} g14 ${x.g.toFixed(4)} g34 ${x.g34.toFixed(4)} ${pc(x.es)}/${pc(x.ds)} | ${x.top}`));
console.log(`FlightPlanner out: ${out.noFP}`);
console.log('12-set order: ' + r12.rows.slice(0, 10).map((x) => x.a).join(', '));
for (const l of L) console.log(l.join(' | '));
console.log(out.unresHeap);
console.log(`F7, ep9 above d8: ${out.lsm}`);
console.log(`property area:\n  ${out.make}\njobs.rs in promise-async: ${out.jobs}`);
console.log(`3.3 walk symbols: ${out.walk}`);
console.log(`FlightPlanner: ${out.fp}`);
for (const t of ['resort-d8', 'tail-loss', 'gc-threads', 'c3', 't1-reach', 'cited']) console.log(`-- ${t}\n${rd(`derived/${t}.tsv`)}`);
console.log(`-- table 4.1\n${out.t41}`);
console.log(`p5:\n  ${out.p5}`);
console.log(out.counters);
