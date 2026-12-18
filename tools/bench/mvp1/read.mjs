#!/usr/bin/env node
// The MVP-1 reader (research 40 item W1-1, row MVP1-PREREG; item W1-14, the arm64 information table).
// It reads the out dir of one MVP-1 job per VM and prints, against node 24.22.1 --jitless (MD-3):
//
//   the 5 tracked suites (MD-2), each with its ratio, interval and MVP-1 word:
//     (a) Octane-7, (b) V8 v7 with all 8 kernels, (c) the TS workload    cross/run.mjs, paired rounds
//     (d) the JetStream 3 M2 list (34 rows)                              jetstream/run.mjs, reps
//     (e) the URL loop S-B (new URL(s).href)                             url-ref/speed.mjs cells
//   beside each suite: the jitless build, d8 13.8.258.54 --jitless and T1 (MD-5, MD-6)
//   the MVP-1 line (MD-4, MD-14): "MVP-1 MET (VM, provisional)" or "MVP-1 OPEN (<k> of 10 cells faster)"
//   the table of the 51 rows, with the slower-row counts beside it (MD-1: not a line), and the per-row
//   compare with the last read (R40 4.4: a fall of more than 2%)
//
//   node tools/bench/mvp1/read.mjs --dir <vm>=<out dir> [--dir <vm>=<out dir>]
//       [--last <vm>=<ep9-mvp1/v1 json>] [--last-jetstream <vm>=<run.mjs json>] --json <file> --txt <file>
//
//   <vm> is x64 or arm64. An out dir holds meta.json (schema ep9-mvp1-job/v1, written by the job),
//   cross-jit.json and cross-jitless.json (cross/run.mjs --out and --out-jitless; comparator
//   node-jitless, beside it d8-jitless), jetstream.json (jetstream/run.mjs; configs ep9, ep9-jitless,
//   node-jitless and d8-138), sblist.json and sb.json (speed.mjs sblist and cells; engines ep9rt,
//   ep9rt-jitless and node-jitless, mode href). A missing file makes its suite "incomplete".
//
// Ratio: the speed of ep9 over the speed of node --jitless (> 1: ep9 is faster).
//   (a)-(c) exit2.mjs reading(): per round, the geomean of the net ratios t(node) / t(ep9) of the
//           suite's workloads; the median of the rounds and the order-statistic interval (31 rounds:
//           ranks 10 and 22). (b) also prints the 7 gate kernels (no RegExp), the GR form.
//   (d)     per rep r, L_r = the geomean over the 34 rows of score(ep9, r) / score(node, r); the median
//           of the L_r and their interval (7 reps: min and max); void when (max - min) / median > 10%
//           (10-quality "Void"; the IQR rule is not used here). Fewer than 6 reps give no interval. The
//           geomean of the row medians (the run.mjs summary form) is printed beside.
//   (e)     per round, t(node --jitless) / t(ep9rt) from speed.mjs cellSeries() (ns per URL).
// Word of a suite: the first of these that holds, the others follow as "also":
//   "no word: incomplete (...)", "no word: <n> reps give no interval (information)", "no word: void
//   (...)", "no word: not fresh (...)", "no word: test run (NOT-PREREG)"; else "faster (whole interval
//   above 1.00)", "slower (whole interval below 1.00)" or "marginal (the interval holds 1.00; P10: run
//   again with 2x rounds)". A cross suite is void also when one of its kernel rows is void (IQR > 5%:
//   10-quality "Void", per kernel) or when the load guard failed after the run. A reason of exit2.mjs
//   reading() that is not information (a wrong harness, a round count, a cut series) makes the suite
//   incomplete. A node other than v24.22.1 in meta.json is a NOT-PREREG line (MD-3).
// Fresh: the cross views and the JetStream configs name the head, clean, with the whole build line of
//   their build (RX1 default: "features jit,rx1; preset jit" / "features rx1; preset jitless", or
//   historical RX0: "features jit; preset jit" / "features none; preset jitless"); the cross run names no
//   uncommitted change; meta.json names the head for both ep9rt builds.
// MVP-1 line: "MVP-1 MET (VM, provisional)" only with an x64 and an arm64 dir at one head, all 10 cells
//   (5 suites x 2 VMs) "faster", T1 on in both jobs, JetStream with at least 7 reps, no NOT-PREREG
//   line and every part fresh. Else "MVP-1 OPEN (<k> of 10 cells faster)" and the reasons. ep9rt runs
//   T0 until the S6 join (MD-12): the URL cell needs no T1.
// Every number is "provisional (no gate host)": the VMs are not gate hosts (10-quality section 3).
// Compare: per row, change = now / last - 1. --last is an earlier read of this tool: a row "fell" when
//   the change is below -2% on the same host (meta CPU, arch and platform); a cross row read on its
//   gross ratio (net invalid) in this read or the last one gets the change, no fell flag. The rows
//   that fell in this read and in the last one (its own fell list) are listed; with 2 dirs, those of
//   both VMs are "named in the read row (R40 4.4)" ("not read" when a VM has no last read or an
//   information-only one).
//   --last-jetstream is a jetstream/run.mjs JSON (its node config: kind node with --jitless, any
//   name): the JetStream rows get the change as information, no fell flag (run.mjs names no CPU model).
//
// Exit: 0 written, every suite of the MVP build is complete (it has a number and no "incomplete"
// reason); 1 written, a suite of the MVP build is incomplete; 2 usage error, or 2 dirs of 2 heads or of
// 2 job sha256.
// Tests: node --test tools/bench/mvp1/read.test.mjs (tools/bench/cross/run.test.mjs loads them too)

import { existsSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { reading } from "../cross/exit2.mjs";
import { OCTANE_7, TS_WORKLOAD, V8V7_7, V8V7_8 } from "../cross/workloads.mjs";
import { geomean, median, medianRanks, verdict } from "../lib/stats.mjs";
import { cellSeries, LABEL } from "../../url-ref/speed.mjs";

export const SCHEMA = "ep9-mvp1/v1";
export const JOB_SCHEMA = "ep9-mvp1-job/v1";
export { LABEL };
export const VMS = ["x64", "arm64"];
export const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
/** The current build lines of `ep9 --version` (crates/ep9_cli args.rs; RX1 default, H27). */
export const BUILD_LINE = { jit: "features jit,rx1; preset jit", jitless: "features rx1; preset jitless" };
/** Allowed build lines per build: RX1 default and historical RX0 (never rx0, ic-stats or other non-shipped features). */
export const BUILD_LINES = {
  jit: [BUILD_LINE.jit, "features jit; preset jit"],
  jitless: [BUILD_LINE.jitless, "features none; preset jitless"],
};
/** True when `line` is an allowed `ep9 --version` build line for `build` ("jit" or "jitless"). */
export function isBuildLine(line, build) {
  return BUILD_LINES[build]?.includes(line) ?? false;
}
const expectedBuildLines = (build) => BUILD_LINES[build].map((l) => `"${l}"`).join(" or ");
/** Engine and config names of the job. */
export const NAMES = {
  node: "node-jitless",
  d8Cross: "d8-jitless",
  jet: { ep9: "ep9", jitless: "ep9-jitless", node: "node-jitless", d8: "d8-138" },
  url: { ep9: "ep9rt", jitless: "ep9rt-jitless", node: "node-jitless", mode: "href" },
};
/** A fall of more than this share of a row (R40 4.4, rule 100 in its row form). */
export const FALL = 0.02;
/** JetStream void rule: the per-rep list range over the median (10-quality "Void"). */
export const JET_VOID = 0.1;
/** The node of the comparator (MD-3); meta.json names the node the job ran. */
export const NODE_WANT = "v24.22.1";
/** JetStream reps the MVP-1 line needs (MD-4). */
export const MET_REPS = 7;
export const NOT_A_LINE = "(not a line, MD-1)";
export const NAMED = "named in the read row (R40 4.4)";

/** The 5 suites (MD-2). */
export const SUITES = [
  { id: "a", label: "Octane-7", kind: "cross", workloads: OCTANE_7, harness: "octane-base" },
  { id: "b", label: "V8 v7, 8 kernels", kind: "cross", workloads: V8V7_8, harness: "base", beside: V8V7_7 },
  { id: "c", label: "TS workload", kind: "cross", workloads: [TS_WORKLOAD], harness: "octane-base" },
  { id: "d", label: "JetStream 3 M2 list", kind: "jet" },
  { id: "e", label: "URL loop S-B", kind: "url" },
];
const SUITE = Object.fromEntries(SUITES.map((s) => [s.id, s]));

export const SIDE_WORD = {
  above: "faster (whole interval above 1.00)",
  below: "slower (whole interval below 1.00)",
  marginal: "marginal (the interval holds 1.00; P10: run again with 2x rounds)",
};

export class UsageError extends Error {}

/** The 34 names of expectations/jetstream-m2.txt. */
export function m2List(root = ROOT) {
  return readFileSync(path.join(root, "expectations/jetstream-m2.txt"), "utf8")
    .split("\n")
    .map((l) => l.trim())
    .filter((l) => l && !l.startsWith("#"));
}

// ---- arguments ----------------------------------------------------------------------------------

export function parseArgs(argv) {
  const o = { dirs: [], last: {}, lastJetstream: {}, json: null, txt: null };
  const pair = (a, v) => {
    const eq = v.indexOf("=");
    const vm = eq > 0 ? v.slice(0, eq) : "";
    if (!VMS.includes(vm) || eq === v.length - 1) throw new UsageError(`${a} wants <x64|arm64>=<path>, got ${v}`);
    return [vm, path.resolve(v.slice(eq + 1))];
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    const val = () => {
      if (i + 1 >= argv.length) throw new UsageError(`${a} needs a value`);
      return argv[++i];
    };
    switch (a) {
      case "--dir": {
        const [vm, dir] = pair(a, val());
        if (o.dirs.some((d) => d.vm === vm)) throw new UsageError(`--dir ${vm} is given twice`);
        o.dirs.push({ vm, dir });
        break;
      }
      case "--last":
      case "--last-jetstream": {
        const [vm, file] = pair(a, val());
        const m = a === "--last" ? o.last : o.lastJetstream;
        if (vm in m) throw new UsageError(`${a} ${vm} is given twice`);
        m[vm] = file;
        break;
      }
      case "--json": o.json = path.resolve(val()); break;
      case "--txt": o.txt = path.resolve(val()); break;
      default: throw new UsageError(`unknown option ${a}`);
    }
  }
  if (!o.dirs.length) throw new UsageError("--dir <vm>=<out dir> is required");
  if (!o.json || !o.txt) throw new UsageError("--json <file> and --txt <file> are required");
  for (const vm of [...Object.keys(o.last), ...Object.keys(o.lastJetstream)]) {
    if (!o.dirs.some((d) => d.vm === vm)) throw new UsageError(`--last or --last-jetstream ${vm}: no --dir ${vm}`);
    if (vm in o.last && vm in o.lastJetstream) throw new UsageError(`${vm}: give --last or --last-jetstream, not both`);
  }
  return o;
}

// ---- input --------------------------------------------------------------------------------------

export const FILES = ["cross-jit.json", "cross-jitless.json", "jetstream.json", "sblist.json", "sb.json"];

function readJson(file) {
  if (!existsSync(file)) return { missing: `no ${path.basename(file)}` };
  try {
    return { data: JSON.parse(readFileSync(file, "utf8")) };
  } catch (e) {
    return { missing: `${path.basename(file)} does not parse (${e.message})` };
  }
}

/** One out dir: meta.json (required) and the part files (a missing one: its suite is incomplete). */
export function loadDir(vm, dir) {
  const m = readJson(path.join(dir, "meta.json"));
  if (m.missing) throw new UsageError(`${dir}: ${m.missing}`);
  const meta = m.data;
  if (meta?.schema !== JOB_SCHEMA) throw new UsageError(`${dir}/meta.json: schema ${JSON.stringify(meta?.schema)}, want ${JOB_SCHEMA}`);
  if (meta.vm !== vm) throw new UsageError(`--dir ${vm}=${dir}: meta.json is of the VM ${JSON.stringify(meta.vm)}`);
  if (!/^[0-9a-f]{40}$/.test(meta.head ?? "")) throw new UsageError(`${dir}/meta.json: head ${JSON.stringify(meta.head)} is not 40 hex`);
  const files = {};
  const missing = {};
  for (const f of FILES) {
    const r = readJson(path.join(dir, f));
    if (r.missing) missing[f] = r.missing;
    else files[f] = r.data;
  }
  return { vm, dir, meta, files, missing };
}

// ---- freshness ----------------------------------------------------------------------------------

/**
 * The build line of a jetstream/run.mjs config version: the text after the first "; " (run.mjs joins
 * the 2 stdout lines of `ep9 --version` with "; "), or null.
 */
export function buildLineOf(version) {
  const v = String(version ?? "");
  const i = v.indexOf("; ");
  return i < 0 ? null : v.slice(i + 2);
}

/**
 * Why the measured binaries are not the head's, clean, of their build: a list of { part, text }
 * (part: cross, cross-jitless, jet, jet-jitless, url, url-jitless); empty when fresh. A missing file
 * gives no reason here (it is "incomplete").
 */
export function freshness(d) {
  const head = d.meta.head;
  const out = [];
  const add = (part, text) => out.push({ part, text });
  const short = (s) => (s == null ? "null" : String(s).slice(0, 12));
  for (const [part, file, build] of [["cross", "cross-jit.json", "jit"], ["cross-jitless", "cross-jitless.json", "jitless"]]) {
    const res = d.files[file];
    if (!res) continue;
    if (res.commit?.ep9 !== head) add(part, `${file}: commit.ep9 is ${short(res.commit?.ep9)}, not the head`);
    const dirty = res.commit?.dirty;
    if (!Array.isArray(dirty)) add(part, `${file}: the run does not say whether the tree had changes`);
    else if (dirty.length) add(part, `${file}: uncommitted changes in ${dirty.join(", ")}`);
    const e = (res.engines ?? []).find((x) => x.id === "ep9");
    if (!isBuildLine(e?.engine_build, build)) add(part, `${file}: the ep9 build line is ${JSON.stringify(e?.engine_build ?? null)}, not ${expectedBuildLines(build)}`);
    if (e?.build?.commit !== head || e?.build?.dirty !== false) add(part, `${file}: the ep9 binary names ${short(e?.build?.commit)} ${e?.build?.dirty === false ? "clean" : e?.build?.dirty ? "dirty" : "(no clean word)"}`);
  }
  const js = d.files["jetstream.json"];
  if (js) {
    if (js.ep9?.commit !== head) for (const part of ["jet", "jet-jitless"]) add(part, `jetstream.json: ep9.commit is ${short(js.ep9?.commit)}, not the head`);
    for (const [part, name, build] of [["jet", NAMES.jet.ep9, "jit"], ["jet-jitless", NAMES.jet.jitless, "jitless"]]) {
      const c = (js.configs ?? []).find((x) => x.name === name);
      if (!c) continue;
      const line = buildLineOf(c.version);
      if (!isBuildLine(line, build)) add(part, `jetstream.json: config ${name} build line is ${JSON.stringify(line)}, not ${expectedBuildLines(build)}`);
      if (c.build?.commit !== head || c.build?.dirty !== false) add(part, `jetstream.json: config ${name} names ${short(c.build?.commit)}, not the head, clean`);
    }
  }
  for (const [part, key] of [["url", "ep9rt"], ["url-jitless", "ep9rt-jitless"]]) {
    const b = d.meta.builds?.[key];
    if (b?.head !== head || b?.dirty !== false) add(part, `meta.json: ${key} was built at ${short(b?.head)}${b?.dirty === false ? "" : " (not clean)"}, not the head`);
  }
  return out;
}

// ---- the suites ---------------------------------------------------------------------------------

/** The interval kind of n samples: "ranks k, m of n" or a range (n < 6). */
function kindOf(n, unit) {
  const r = medianRanks(n);
  if (!r) return `range of ${n} ${unit} (not a 95% interval)`;
  return r[0] === 1 && r[1] === n ? `min-max of ${n} ${unit} (ranks 1, ${n})` : `ranks ${r[0]}, ${r[1]} of ${n} ${unit}`;
}

// reading() reasons that are information here: the run is provisional on every VM; the per-round
// void, a void kernel row ("row not valid", gate-host runs only) and a net invalid row are read below.
const READING_ONLY = [/^provisional run \(/, /^not a gate host$/, /^per-round geomeans void /, /^no interval \(n = /, /^row not valid: /];

/**
 * A cross suite (a, b or c) of one ep9-cross/v1 view: exit2.mjs reading() of its workloads against
 * `comparator` (node-jitless; d8-jitless for the d8 cell).
 */
export function crossSuite(res, id, comparator = NAMES.node) {
  const s = SUITE[id];
  const one = (workloads) => {
    const r = reading(res, { id: `${id}-${comparator}`, label: s.label, workloads, comparator, threshold: 1, harness: s.harness });
    const out = { comparator, workloads, value: null, interval: null, n: null, unit: "rounds", side: null, incomplete: [], voids: [] };
    if (r.status === "incomplete") return { ...out, incomplete: r.reasons };
    const v = r.net;
    if (!v) out.incomplete.push("net ratios invalid in a row (net time <= 0): no net reading");
    for (const why of r.reasons) if (!READING_ONLY.some((re) => re.test(why)) && !why.startsWith("net ratios invalid")) out.incomplete.push(why);
    if (v?.void) out.voids.push(`IQR of the per-round geomeans ${v.iqrPct.toFixed(1)}% > 5%`);
    // 10-quality "Void": the IQR rule holds per kernel. reading() names a void row only on a gate
    // host, and the VMs are none, so the reader reads each row here.
    for (const w of workloads) {
      const row = res.M.ratios.find((x) => x.workload === w && x.comparator === comparator);
      if (row.void) out.voids.push(`kernel ${w}: IQR ${(row.net ?? row.gross).iqrPct.toFixed(1)}% > 5% (P10 per kernel)`);
    }
    const after = res.load?.after;
    if (after && after.pass === false && after.limit !== null) out.voids.push(`the load guard failed after the run (load ${after.load1}, limit ${after.limit})`);
    if (!v) return out;
    return { ...out, value: v.median, interval: v.interval, ranks: v.ranks, n: v.n, side: v.side, iqrPct: v.iqrPct, kind: kindOf(v.n, "rounds"), series: v.series, geomean_of_medians: r.geomean_of_medians?.net ?? null };
  };
  const out = { id, label: s.label, ...one(s.workloads) };
  if (s.beside) out.beside = one(s.beside);
  return out;
}

/** The scores of one config per row and rep (an array of reps per row; a hole = no score). */
function scores(js, config) {
  const t = {};
  for (const r of js.runs ?? []) {
    if (r.config !== config || !Number.isFinite(r.score) || !(r.score > 0)) continue;
    (t[r.name] ??= [])[r.rep] = r.score;
  }
  return t;
}

/** One sample list as a row or suite value: the median and its interval (n >= 6) or range (n < 6). */
function spread(xs, unit) {
  const v = verdict(xs, 1);
  const lo = Math.min(...xs);
  const hi = Math.max(...xs);
  const range = v.interval ? null : [lo, hi];
  const ends = v.interval ?? range;
  const side = ends[0] > 1 ? "above" : ends[1] < 1 ? "below" : "marginal";
  return { value: v.median, interval: v.interval, range, lo: ends[0], hi: ends[1], n: xs.length, ranks: v.ranks, unit, kind: kindOf(xs.length, unit), side, iqrPct: v.iqrPct, rangePct: (100 * (hi - lo)) / v.median };
}

/**
 * The JetStream suite: sub against comp, per rep. Rows = the M2 list (`names`); every row needs a
 * score of both configs in every rep (the run.mjs rule), else the suite is incomplete.
 */
export function jetSuite(js, sub, comp, names = m2List()) {
  const out = { id: "d", label: SUITE.d.label, sub, comparator: comp, value: null, interval: null, n: null, unit: "reps", side: null, incomplete: [], voids: [], rows: [] };
  const reps = js?.reps;
  if (!Number.isInteger(reps) || reps < 1) return { ...out, incomplete: [`jetstream.json names no reps (${JSON.stringify(reps ?? null)})`] };
  const cfgs = new Set((js.configs ?? []).map((c) => c.name));
  for (const c of [sub, comp]) if (!cfgs.has(c)) out.incomplete.push(`no config ${c} in jetstream.json`);
  if (out.incomplete.length) return out;
  const listed = (js.table ?? []).map((r) => r.name);
  if (listed.length !== names.length || listed.some((n, i) => n !== names[i])) out.incomplete.push(`the jetstream.json rows are not the ${names.length} rows of the M2 list`);
  const a = scores(js, sub);
  const b = scores(js, comp);
  const per = [];
  const short = [];
  for (const name of names) {
    const ratios = [];
    for (let r = 0; r < reps; r++) {
      const x = a[name]?.[r];
      const y = b[name]?.[r];
      if (x === undefined || y === undefined) short.push(`${name} rep ${r} (${x === undefined ? sub : comp})`);
      else ratios.push(x / y);
    }
    per.push(ratios);
    const ok = ratios.length === reps;
    out.rows.push({ row: name, ...(ok ? spread(ratios, "reps") : { value: null, n: ratios.length, unit: "reps" }) });
  }
  if (short.length) out.incomplete.push(`no score for ${short.length > 4 ? `${short.slice(0, 4).join(", ")} and ${short.length - 4} more` : short.join(", ")}`);
  if (out.incomplete.length) return out;
  const L = Array.from({ length: reps }, (_, r) => geomean(per.map((xs) => xs[r])));
  const s = spread(L, "reps");
  if (s.rangePct > 100 * JET_VOID) out.voids.push(`the per-rep list range ${s.rangePct.toFixed(1)}% of the median > 10%`);
  const medians = names.map((name) => median(a[name].slice(0, reps)) / median(b[name].slice(0, reps)));
  return { ...out, ...s, side: s.interval ? s.side : "insufficient data", series: L, geomean_of_medians: geomean(medians) };
}

/** The URL suite: per round t(comp) / t(sub) (ns per URL of speed.mjs cellSeries; > 1: sub faster). */
export function urlSuite(cells, sub, comp) {
  const out = { id: "e", label: SUITE.e.label, sub, comparator: comp, value: null, interval: null, n: null, unit: "rounds", side: null, incomplete: [], voids: [] };
  const mode = NAMES.url.mode;
  if (!cells || cells.kind !== "cells") return { ...out, incomplete: ["sb.json is not a speed.mjs cells file"] };
  const names = (cells.engines ?? []).map((e) => e.name);
  const why = (e) => {
    const key = `${e} ${mode}`;
    if (!names.includes(e)) return `no engine ${e} in sb.json`;
    if (key in (cells.refused ?? {})) return `the ${key} cell is refused`;
    if (key in (cells.failed ?? {})) return `the ${key} cell failed`;
    return `the ${key} cell has not every round`;
  };
  const a = names.includes(sub) && (cells.modes ?? []).includes(mode) ? cellSeries(cells, sub, mode) : null;
  const b = names.includes(comp) && (cells.modes ?? []).includes(mode) ? cellSeries(cells, comp, mode) : null;
  if (!a) out.incomplete.push(why(sub));
  if (!b) out.incomplete.push(why(comp));
  if (out.incomplete.length) return out;
  const xs = a.map((x, r) => b[r] / x);
  const v = verdict(xs, 1);
  if (v.void) out.voids.push(`IQR of the per-round ratios ${v.iqrPct.toFixed(1)}% > 5%`);
  const lo = v.interval ? v.interval[0] : Math.min(...xs);
  const hi = v.interval ? v.interval[1] : Math.max(...xs);
  const range = v.interval ? null : [lo, hi];
  return { ...out, value: v.median, interval: v.interval, range, lo, hi, ranks: v.ranks, n: v.n, side: v.side, void: v.void, iqrPct: v.iqrPct, kind: kindOf(v.n, "rounds"), series: xs };
}

// ---- words --------------------------------------------------------------------------------------

/** The word of one suite, and the other reasons ("also"). */
export function suiteWord(s, { notFresh = [], testRun = false } = {}) {
  const list = [];
  if (s.incomplete.length) list.push(`no word: incomplete (${s.incomplete.join("; ")})`);
  if (!s.incomplete.length && s.value != null && !s.interval) list.push(`no word: ${s.n} ${s.unit} give no interval (information)`);
  if (s.voids.length) list.push(`no word: void (${s.voids.join("; ")})`);
  if (notFresh.length) list.push(`no word: not fresh (${notFresh.join("; ")})`);
  if (testRun) list.push("no word: test run (NOT-PREREG)");
  const side = s.interval ? SIDE_WORD[s.side] : null;
  if (!list.length) return { word: side, also: [] };
  return { word: list[0], also: list.slice(1) };
}

const FRESH_PARTS = { a: ["cross"], b: ["cross"], c: ["cross"], d: ["jet"], e: ["url"] };
const FRESH_PARTS_JITLESS = { a: ["cross-jitless"], b: ["cross-jitless"], c: ["cross-jitless"], d: ["jet-jitless"], e: ["url-jitless"] };
const notFreshOf = (fresh, parts) => fresh.filter((f) => parts.includes(f.part)).map((f) => f.text);

/** One VM: every suite of both builds, d8 and T1 beside, the rows. */
export function readVm(d, { names = m2List() } = {}) {
  const fresh = freshness(d);
  const meta = d.meta;
  const notPrereg = [...(Array.isArray(meta.not_prereg) ? meta.not_prereg : [])];
  if (meta.node?.version !== NODE_WANT) notPrereg.push(`node ${meta.node?.version ?? "(none)"} in meta.json, not ${NODE_WANT} (the comparator of MD-3)`);
  const testRun = notPrereg.length > 0;
  const t1 = String(meta.t1?.flag ?? "");
  const d8 = meta.d8?.present ? { present: true, version: meta.d8.version ?? null, tarball_sha256: meta.d8.tarball_sha256 ?? null } : { present: false, reason: meta.d8?.reason ?? "meta.json says nothing" };
  const miss = (f) => d.missing[f];
  const suites = {};
  for (const s of SUITES) {
    let mvp;
    let jl;
    let d8s = null;
    if (s.kind === "cross") {
      const jit = d.files["cross-jit.json"];
      const jless = d.files["cross-jitless.json"];
      mvp = jit ? crossSuite(jit, s.id) : { id: s.id, label: s.label, value: null, interval: null, incomplete: [miss("cross-jit.json")], voids: [] };
      jl = jless ? crossSuite(jless, s.id) : { id: s.id, label: s.label, value: null, interval: null, incomplete: [miss("cross-jitless.json")], voids: [] };
      if (d8.present && jit) d8s = crossSuite(jit, s.id, NAMES.d8Cross);
    } else if (s.kind === "jet") {
      const js = d.files["jetstream.json"];
      const none = { id: s.id, label: s.label, value: null, interval: null, incomplete: [miss("jetstream.json")], voids: [], rows: [] };
      mvp = js ? jetSuite(js, NAMES.jet.ep9, NAMES.jet.node, names) : none;
      jl = js ? jetSuite(js, NAMES.jet.jitless, NAMES.jet.node, names) : none;
      if (d8.present && js) d8s = jetSuite(js, NAMES.jet.ep9, NAMES.jet.d8, names);
    } else {
      const cells = d.files["sb.json"];
      const listMissing = miss("sblist.json");
      const none = () => ({ id: s.id, label: s.label, value: null, interval: null, incomplete: [miss("sb.json")], voids: [] });
      mvp = cells ? urlSuite(cells, NAMES.url.ep9, NAMES.url.node) : none();
      jl = cells ? urlSuite(cells, NAMES.url.jitless, NAMES.url.node) : none();
      if (listMissing) for (const x of [mvp, jl]) x.incomplete = [...x.incomplete, listMissing];
    }
    const w = suiteWord(mvp, { notFresh: notFreshOf(fresh, FRESH_PARTS[s.id]), testRun });
    const wj = suiteWord(jl, { notFresh: notFreshOf(fresh, FRESH_PARTS_JITLESS[s.id]), testRun });
    suites[s.id] = { id: s.id, label: s.label, mvp: { ...mvp, ...w }, jitless: { ...jl, ...wj }, d8: d8s, t1: s.kind === "url" ? "ep9rt runs T0 until the S6 join (MD-12)" : t1 ? `on (flag ${t1})` : "not built (W1-7 not on the line)" };
  }
  const sbl = d.files["sblist.json"];
  const vm = {
    vm: d.vm,
    dir: d.dir,
    head: meta.head,
    job_sha256: meta.job_sha256 ?? null,
    prereg_row: meta.prereg_row ?? null,
    host: { cpu: meta.host?.cpu ?? null, arch: meta.host?.arch ?? null, platform: meta.host?.platform ?? null },
    node: meta.node ?? null,
    t1: t1 || null,
    d8,
    not_prereg: notPrereg,
    parts: meta.parts ?? null,
    fresh: fresh.map((f) => `${f.part}: ${f.text}`),
    reps: suites.d.mvp.n ?? d.files["jetstream.json"]?.reps ?? null,
    sblist: sbl ? { urls: sbl.urls ?? null, kept: sbl.kept ?? null } : null,
    suites,
  };
  vm.rows = rowsTable(vm, d, names);
  return vm;
}

// ---- the table ----------------------------------------------------------------------------------

const rowKey = (r) => `${r.suite} ${r.row}`;

/** The row word: the side of the interval or range, and its kind. */
function rowWord(x) {
  if (x.value == null) return "incomplete";
  if (x.void) return `void (IQR ${x.iqrPct.toFixed(1)}% > 5%)`;
  const side = x.lo > 1 ? "faster" : x.hi < 1 ? "slower" : "holds 1.00";
  return x.range ? `${side}: range of ${x.n} ${x.unit ?? "reps"} (not a 95% interval)` : side;
}

/** The end of the kind of a cross row read on its gross ratio (net invalid in a round). */
const GROSS_KIND = ", gross (net invalid)";

/** A cross ratio row as a row value (the net ratio; the gross one when net is invalid). */
function crossRow(res, workload, comparator) {
  const r = res?.M?.ratios?.find((x) => x.workload === workload && x.comparator === comparator);
  if (!r) return { value: null };
  const v = r.net ?? r.gross;
  const ends = v.interval ?? [Math.min(...v.ratios), Math.max(...v.ratios)];
  return { value: v.median, interval: v.interval, range: v.interval ? null : ends, lo: ends[0], hi: ends[1], n: v.n, unit: "rounds", kind: `${kindOf(v.n, "rounds")}${r.net ? "" : GROSS_KIND}`, metric: r.net ? "net" : "gross", void: v.void, iqrPct: v.iqrPct };
}

/**
 * The 51 rows of one VM: suite, row, ratio, its interval or range (kind named), the row word, the
 * jitless build's ratio, the d8 ratio; compare() adds last, change and fell.
 */
export function rowsTable(vm, d, names = m2List()) {
  const rows = [];
  const push = (suite, row, x, jitless, d8) =>
    rows.push({ suite, row, ratio: x.value ?? null, lo: x.value == null ? null : x.lo, hi: x.value == null ? null : x.hi, kind: x.kind ?? null, metric: x.metric ?? null, word: rowWord(x), jitless: jitless ?? null, d8: d8 ?? null, last: null, change: null, fell: null });
  const jit = d.files["cross-jit.json"];
  const jless = d.files["cross-jitless.json"];
  for (const id of ["a", "b", "c"]) {
    for (const w of SUITE[id].workloads) {
      push(id, w, crossRow(jit, w, NAMES.node), crossRow(jless, w, NAMES.node).value, vm.d8.present ? crossRow(jit, w, NAMES.d8Cross).value : null);
    }
  }
  const sd = vm.suites.d;
  for (const name of names) {
    const x = sd.mvp.rows?.find((r) => r.row === name) ?? { value: null };
    const j = sd.jitless.rows?.find((r) => r.row === name);
    const e = sd.d8?.rows?.find((r) => r.row === name);
    push("d", name, x, j?.value, e?.value);
  }
  const se = vm.suites.e;
  push("e", "href", se.mvp, se.jitless.value, null);
  return rows;
}

/** The counts beside the table (MD-1, R40 4.4): each is information, not a line. */
export function counts(rows) {
  const by = (f) => {
    const hit = rows.filter(f);
    const per = Object.fromEntries(SUITES.map((s) => [s.id, hit.filter((r) => r.suite === s.id).length]));
    return { n: hit.length, per, rows: hit.map(rowKey) };
  };
  const num = rows.filter((r) => r.ratio != null);
  const worst = num.reduce((w, r) => (!w || r.ratio < w.ratio ? r : w), null);
  return {
    rows: rows.length,
    with_number: num.length,
    slower_median: by((r) => r.ratio != null && r.ratio < 1),
    slower_whole: by((r) => r.ratio != null && r.hi < 1),
    holds_one: by((r) => r.ratio != null && r.lo <= 1 && r.hi >= 1),
    worst: worst ? { row: rowKey(worst), ratio: worst.ratio } : null,
  };
}

// ---- compare ------------------------------------------------------------------------------------

/** The last read of a VM: an ep9-mvp1/v1 read (kind mvp1) or a jetstream/run.mjs JSON (kind jetstream). */
export function loadLast(vm, file, kind, names = m2List()) {
  const r = readJson(file);
  if (r.missing) throw new UsageError(`${file}: ${r.missing}`);
  const j = r.data;
  if (kind === "mvp1") {
    if (j?.schema !== SCHEMA) throw new UsageError(`--last ${vm}=${file}: schema ${JSON.stringify(j?.schema)}, want ${SCHEMA}`);
    const v = (j.vms ?? []).find((x) => x.vm === vm);
    if (!v) throw new UsageError(`--last ${vm}=${file}: the read has no ${vm} part`);
    return { kind, source: file, head: v.head ?? j.head ?? null, host: v.host ?? null, rows: v.rows ?? [], fell: v.fell ?? [] };
  }
  if (!Array.isArray(j?.runs) || !Array.isArray(j?.configs)) throw new UsageError(`--last-jetstream ${vm}=${file}: not a jetstream/run.mjs JSON`);
  const node = j.configs.find((c) => c.kind === "node" && (c.flags ?? []).includes("--jitless"));
  const ep9 = j.configs.find((c) => c.kind === "ep9" && isBuildLine(buildLineOf(c.version), "jit")) ?? j.configs.find((c) => c.name === "ep9");
  if (!node || !ep9) throw new UsageError(`--last-jetstream ${vm}=${file}: no node --jitless config or no ep9 config`);
  const s = jetSuite(j, ep9.name, node.name, names);
  return {
    kind,
    source: file,
    head: j.ep9?.commit ?? null,
    configs: { ep9: ep9.name, node: node.name },
    list: { value: s.value, geomean_of_medians: s.geomean_of_medians ?? null, n: s.n, incomplete: s.incomplete },
    rows: s.rows.map((r) => ({ suite: "d", row: r.row, ratio: r.value ?? null })),
    fell: [],
  };
}

const sameHost = (a, b) => !!a && !!b && ["cpu", "arch", "platform"].every((k) => a[k] != null && a[k] === b[k]);

/** A row read on its gross ratio; a read of an older reader has no metric, only the kind. */
const isGross = (r) => r?.metric === "gross" || (r?.metric == null && (r?.kind ?? "").endsWith(GROSS_KIND));

/**
 * Per row: last ratio, change = now / last - 1, fell (change below -2% on the same host). A cross row
 * read on its gross ratio (net invalid) in this read or the last one gets the change, but no fell
 * flag: the gross ratio holds the empty-script time, so it is not the net ratio of the other read.
 */
export function compare(rows, last, host) {
  if (!last) return { rows, fell: [], fell_twice: [], info_only: false, same_host: null };
  const info = last.kind !== "mvp1" || !sameHost(host, last.host);
  const by = new Map(last.rows.map((r) => [rowKey(r), r]));
  const out = rows.map((r) => {
    const lr = by.get(rowKey(r));
    const l = lr?.ratio;
    if (l == null || r.ratio == null) return r;
    const change = r.ratio / l - 1;
    return { ...r, last: l, change, fell: info || isGross(r) || isGross(lr) ? null : change < -FALL };
  });
  const fell = out.filter((r) => r.fell).map(rowKey);
  const lastFell = new Set(last.fell ?? []);
  return { rows: out, fell, fell_twice: fell.filter((k) => lastFell.has(k)), info_only: info, same_host: last.kind === "mvp1" ? sameHost(host, last.host) : null };
}

// ---- the MVP-1 line -----------------------------------------------------------------------------

/** The cells (suite words of the MVP build), the count of "faster" and the MVP-1 line with its reasons. */
export function words(vms) {
  const cells = [];
  const reasons = [];
  for (const v of vms) {
    for (const s of SUITES) {
      const w = v.suites[s.id].mvp.word;
      cells.push({ vm: v.vm, suite: s.id, word: w, faster: w === SIDE_WORD.above });
      if (w !== SIDE_WORD.above) reasons.push(`${v.vm} (${s.id}) ${s.label}: ${w}`);
    }
    if (!v.t1) reasons.push(`${v.vm}: T1 not built (W1-7 not on the line); MD-5 needs T1 on in the ep9 cells`);
    if (!(v.reps >= MET_REPS)) reasons.push(`${v.vm}: JetStream has ${v.reps ?? "no"} reps; MVP-1 needs ${MET_REPS} (MD-4)`);
    if (v.not_prereg.length) reasons.push(`${v.vm}: test run (NOT-PREREG)`);
    if (v.fresh.length) reasons.push(`${v.vm}: not fresh (${v.fresh.length} reasons)`);
  }
  const k = cells.filter((c) => c.faster).length;
  const have = vms.map((v) => v.vm);
  let line;
  if (have.length === 2) {
    line = !reasons.length ? "MVP-1 MET (VM, provisional)" : `MVP-1 OPEN (${k} of 10 cells faster)`;
  } else {
    const other = VMS.find((x) => x !== have[0]);
    line = `MVP-1 OPEN (${k} of 5 cells on ${have[0]}; ${other} not read)`;
    reasons.push(`${other} not read (MD-4: both VMs at one head)`);
  }
  return { line, k, total: cells.length, cells, reasons };
}

// ---- the read -----------------------------------------------------------------------------------

/** The whole read: { dirs: [{vm, dir}], last: {vm: file}, lastJetstream: {vm: file} } -> the ep9-mvp1/v1 object. */
export function readAll({ dirs, last = {}, lastJetstream = {} }, { names = m2List() } = {}) {
  const loaded = dirs.map(({ vm, dir }) => loadDir(vm, dir));
  const heads = [...new Set(loaded.map((d) => d.meta.head))];
  if (heads.length > 1) throw new UsageError(`the dirs are of 2 heads: ${loaded.map((d) => `${d.vm} ${d.meta.head}`).join(", ")}`);
  const jobs = [...new Set(loaded.map((d) => d.meta.job_sha256 ?? null))];
  if (jobs.length > 1) throw new UsageError(`the dirs are of 2 jobs: ${loaded.map((d) => `${d.vm} ${d.meta.job_sha256}`).join(", ")}`);
  const vms = [];
  for (const d of loaded) {
    const v = readVm(d, { names });
    const l = d.vm in last ? loadLast(d.vm, last[d.vm], "mvp1", names) : d.vm in lastJetstream ? loadLast(d.vm, lastJetstream[d.vm], "jetstream", names) : null;
    const c = compare(v.rows, l, v.host);
    v.rows = c.rows;
    v.fell = c.fell;
    v.fell_twice = c.fell_twice;
    v.last = l && { kind: l.kind, source: l.source, head: l.head, info_only: c.info_only, same_host: c.same_host, ...(l.list ? { list: l.list, configs: l.configs } : {}) };
    v.counts = counts(v.rows);
    vms.push(v);
  }
  // R40 4.4: a row fell on both VMs in 2 reads in a row. Not read when a VM has no last read, or one
  // that is information only (another host, a run.mjs JSON): that VM has no fell list.
  const notRead = vms.map((v) => (!v.last ? `${v.vm}: no last read` : v.last.info_only ? `${v.vm}: information only` : null)).filter(Boolean);
  const named = vms.length === 2 && !notRead.length ? vms[0].fell_twice.filter((k) => vms[1].fell_twice.includes(k)) : null;
  const w = words(vms);
  // A suite of the MVP build is incomplete when it has no number or an "incomplete" reason.
  const incomplete = vms.flatMap((v) => SUITES.filter((s) => v.suites[s.id].mvp.value == null || v.suites[s.id].mvp.incomplete.length > 0).map((s) => `${v.vm} (${s.id})`));
  return {
    schema: SCHEMA,
    label: LABEL,
    ratio: "the speed of ep9 / the speed of node 24.22.1 --jitless (> 1: ep9 is faster)",
    head: heads[0],
    job_sha256: jobs[0],
    prereg_row: loaded[0].meta.prereg_row ?? null,
    mvp1: w,
    vms,
    named,
    named_not_read: vms.length === 2 && notRead.length ? notRead : null,
    incomplete,
    exit: incomplete.length ? 1 : 0,
  };
}

// ---- text ---------------------------------------------------------------------------------------

const f4 = (x) => (x == null ? "-" : x.toFixed(4));
const pct = (x) => (x == null ? "-" : `${x >= 0 ? "+" : ""}${(100 * x).toFixed(1)}%`);
const ends = (s) => (s.interval ? `[${f4(s.interval[0])}-${f4(s.interval[1])}]` : s.range ? `range ${f4(s.range[0])}-${f4(s.range[1])}` : "-");
const cell = (s) => (s.value == null ? "-" : `${f4(s.value)} ${ends(s)}`);
const sideShort = { above: "ep9 faster", below: "ep9 slower", marginal: "holds 1.00", "insufficient data": "no interval" };

function d8Cell(v, s) {
  if (!v.d8.present) return `not present: ${v.d8.reason}`;
  if (s.id === "e") return "no d8 cell (the job runs no d8 URL cell)";
  const x = s.d8;
  if (!x || x.value == null) return `no number (${x?.incomplete?.join("; ") || "no d8 rows"})`;
  return `${cell(x)} ${sideShort[x.side] ?? ""}`.trim();
}

export function renderText(r) {
  const L = [];
  L.push(`MVP-1 read (R40 W1-1; ${SCHEMA}). Every number: ${LABEL}.`);
  L.push(`Head ${r.head}; job sha256 ${r.job_sha256 ?? "-"}; prereg row ${r.prereg_row ?? "-"}.`);
  L.push(`Ratio = ${r.ratio}.`);
  L.push("");
  L.push(r.mvp1.line);
  for (const x of r.mvp1.reasons) L.push(`  - ${x}`);
  for (const v of r.vms) {
    L.push("");
    L.push(`== ${v.vm}: ${v.host.cpu ?? "cpu ?"} (${v.host.arch ?? "?"}, ${v.host.platform ?? "?"}); node ${v.node?.version ?? "?"}${v.node?.sha256 ? ` sha256 ${v.node.sha256.slice(0, 12)}` : ""}; JetStream ${v.reps ?? "?"} reps; out dir ${v.dir}`);
    L.push(v.fresh.length ? `Not fresh: ${v.fresh.join("; ")}.` : "Fresh: every part names the head, clean, with its build line.");
    for (const x of v.not_prereg) L.push(`NOT-PREREG: ${x}`);
    L.push(`T1: ${v.t1 ? `on (flag ${v.t1})` : "not built (W1-7 not on the line)"}. d8 13.8: ${v.d8.present ? `present (${v.d8.version ?? "?"}, tarball sha256 ${(v.d8.tarball_sha256 ?? "?").slice(0, 12)})` : `not present: ${v.d8.reason}`}.`);
    if (v.parts) L.push(`Job parts rc: ${Object.entries(v.parts).map(([k, x]) => `${k} ${x}`).join(", ")}.`);
    L.push("");
    L.push(`| suite | ep9 / node --jitless | interval | word | jitless build | d8 13.8 (ep9 / d8) | T1 |`);
    L.push("|---|---|---|---|---|---|---|");
    for (const s of SUITES) {
      const x = v.suites[s.id];
      const m = x.mvp;
      const j = x.jitless;
      L.push(`| (${s.id}) ${s.label} | ${f4(m.value)} | ${m.value == null ? "-" : `${ends(m)} ${m.kind ?? ""}`.trim()} | ${m.word} | ${cell(j)}: ${j.word} | ${d8Cell(v, x)} | ${x.t1} |`);
    }
    L.push(`(${LABEL}: every number of the table above.)`);
    for (const s of SUITES) {
      const x = v.suites[s.id];
      for (const a of x.mvp.also) L.push(`(${s.id}) also: ${a}`);
    }
    const a = v.suites.a.mvp;
    const b = v.suites.b.mvp;
    const dd = v.suites.d;
    if (a.geomean_of_medians != null) L.push(`(a) geomean of the 7 row medians (net): ${f4(a.geomean_of_medians)} (${LABEL})`);
    if (b.beside) L.push(`(b) beside, the 7 gate kernels (no RegExp, the GR form): ${b.beside.value == null ? `no number (${b.beside.incomplete.join("; ")})` : `${cell(b.beside)} ${sideShort[b.beside.side] ?? ""}`.trim()} (${LABEL})`);
    if (dd.mvp.geomean_of_medians != null) L.push(`(d) geomean of the 34 row medians (the run.mjs summary form): ${f4(dd.mvp.geomean_of_medians)}; jitless build ${f4(dd.jitless.geomean_of_medians)} (${LABEL})`);
    if (dd.mvp.series) L.push(`(d) per-rep list L_r: ${dd.mvp.series.map(f4).join(", ")}; range ${dd.mvp.rangePct.toFixed(1)}% of the median (void above 10%)`);
    L.push(`(e) ep9rt runs T0 until the S6 join (MD-12)${v.sblist ? `; S-B list ${v.sblist.kept} of ${v.sblist.urls} lines` : ""}`);
    if (v.last?.list) L.push(`Last JetStream (${v.last.source}; configs ${v.last.configs.ep9} / ${v.last.configs.node}; head ${(v.last.head ?? "?").slice(0, 12)}): list ${f4(v.last.list.value)} (median of ${v.last.list.n ?? "?"} per-rep L_r), geomean of the row medians ${f4(v.last.list.geomean_of_medians)} (${LABEL})`);
    L.push("");
    L.push(`${v.rows.length} rows (${LABEL}; ratio = ep9 / node --jitless; last = ${v.last ? `${v.last.kind} read ${v.last.source}${v.last.info_only ? ", information only: no fell flag" : ""}` : "none"}):`);
    L.push("");
    L.push("| suite | row | ratio | interval or range | kind | row word | jitless | d8 | last | change | fell |");
    L.push("|---|---|---|---|---|---|---|---|---|---|---|");
    for (const x of v.rows) {
      L.push(`| ${x.suite} | ${x.row} | ${f4(x.ratio)} | ${x.ratio == null ? "-" : `${f4(x.lo)}-${f4(x.hi)}`} | ${x.kind ?? "-"} | ${x.word} | ${f4(x.jitless)} | ${f4(x.d8)} | ${f4(x.last)} | ${pct(x.change)} | ${x.fell == null ? "-" : x.fell ? "FELL" : "no"} |`);
    }
    L.push("");
    const c = v.counts;
    const per = (q) => SUITES.map((s) => `${s.id} ${q.per[s.id]}`).join(", ");
    L.push(`Slower rows by the median: ${c.slower_median.n} of ${c.with_number} with a number (${per(c.slower_median)}) ${NOT_A_LINE}`);
    L.push(`Slower rows by the whole interval or range: ${c.slower_whole.n} (${per(c.slower_whole)}) ${NOT_A_LINE}`);
    L.push(`Rows whose interval or range holds 1.00: ${c.holds_one.n} (${per(c.holds_one)}) ${NOT_A_LINE}`);
    L.push(`Worst row: ${c.worst ? `${c.worst.row} ${f4(c.worst.ratio)}` : "none"} ${NOT_A_LINE}`);
    if (v.last && !v.last.info_only) {
      L.push(`Rows that fell more than 2% since the last read: ${v.fell.length ? v.fell.join(", ") : "none"} ${NOT_A_LINE}`);
      L.push(`Rows that fell in this read and in the last one: ${v.fell_twice.length ? v.fell_twice.join(", ") : "none"} ${NOT_A_LINE}`);
    } else {
      L.push(`Rows that fell more than 2%: not read (${v.last ? "the last read is information only: another host or a run.mjs JSON" : "no last read"}) ${NOT_A_LINE}`);
    }
  }
  if (r.named || r.named_not_read) {
    L.push("");
    L.push(`Rows that fell on both VMs in 2 reads in a row (${NAMED}): ${r.named ? (r.named.length ? r.named.join(", ") : "none") : `not read (${r.named_not_read.join("; ")})`} ${NOT_A_LINE}`);
  }
  L.push("");
  L.push(`Exit ${r.exit}: ${r.exit ? `a suite of the MVP build is incomplete (${r.incomplete.join(", ")})` : "every suite of the MVP build is complete (it has a number)"}.`);
  return `${L.join("\n")}\n`;
}

// ---- main ---------------------------------------------------------------------------------------

function main() {
  const argv = process.argv.slice(2);
  if (argv.includes("-h") || argv.includes("--help")) {
    // The usage is the comment at the top of this file.
    const src = readFileSync(fileURLToPath(import.meta.url), "utf8").split("\n");
    process.stdout.write(`${src.slice(1, src.findIndex((l, i) => i > 0 && !l.startsWith("//"))).map((l) => l.replace(/^\/\/ ?/, "")).join("\n")}\n`);
    return;
  }
  let r;
  let o;
  try {
    o = parseArgs(argv);
    r = readAll(o);
  } catch (err) {
    if (err instanceof UsageError) {
      console.error(`read.mjs: ${err.message}`);
      process.exit(2);
    }
    throw err;
  }
  const text = renderText(r);
  writeFileSync(o.json, `${JSON.stringify(r, null, 1)}\n`);
  writeFileSync(o.txt, text);
  // exitCode, not exit(): a write to a pipe can be async, and exit() would cut the text.
  process.exitCode = r.exit;
  process.stdout.write(text);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === path.resolve(process.argv[1])) {
  main();
}
