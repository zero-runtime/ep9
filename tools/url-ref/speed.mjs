#!/usr/bin/env node
// ep9 code (research 38 section 10.3; phase U5c): the runner and the reader of the URL speed read.
// The VM job runs it on ep9-x64 and ep9-arm64 (never CI, never the Mac for a number); the
// statistics are tools/bench/lib/stats.mjs (PERF-NOISE). tools/url-ref/README.md "The speed read".
//
//   node speed.mjs sa      --sets DIR --ep9 URLBENCH --ada NAME=ADA_REF [--ada ...] [--cpu N]
//                          [--rounds 31] [--warmup-rounds 1] [--parses 2000000] --out FILE
//   node speed.mjs counts  --tool cachegrind|dhat --valgrind BIN --sets DIR --ep9 URLBENCH
//                          --ada NAME=ADA_REF [...] [--parses N] [--jobs N] --work DIR --out FILE
//   node speed.mjs sblist  --list FILE --script URL_NEW --ep9rt BIN --node BIN --work DIR
//                          --out-list FILE --out FILE
//   node speed.mjs cells   --list FILE --script URL_NEW --engine NAME=CMD[,ARG...] [...]
//                          --modes MODE[,MODE...] [--engine-modes NAME=MODE[,MODE...] ...]
//                          --expect-from NAME [--rounds 31] [--warmup-rounds 1] [--passes 3]
//                          --work DIR --out FILE
//   node speed.mjs summary [--meta FILE] [--sets DIR] [--sa FILE] [--ir FILE] [--dhat FILE]
//                          [--sblist FILE] [--sb FILE] [--bw FILE] [--split FILE]
//                          [--residual FILE] [--classes FILE --variant-kind vK=KIND ...]
//                          [--vm FILE --variant-kind vK=KIND ...] --txt FILE --json FILE
//
// sa (aim S-A). Sides: ep9_url (urlbench run) and each ada build (ada_ref bench). A round runs
// every set (DS1-DS4 of sets.tsv) on every side, one process each, with the set on stdin; the
// set order rotates by one per round, and per set the side order rotates by one per round from
// a start that differs per set (the order rule of tools/bench/cross/run.mjs). Each run does the
// check pass, WARMUP_PASSES passes, then ceil(parses / URLs) timed passes; every side of a set
// gets the same passes. --cpu pins every run to one cpu (taskset). The warm-up rounds are
// dropped.
// counts (S-A instructions, S-C allocations). Each set on each side under valgrind, twice: a =
// ceil(parses / URLs) timed passes, then 2a, no warm-up pass. (count at 2a - count at a) / (a x
// URLs) is the count per entry; the fixed costs (start, the set read, the check pass) cancel.
// cachegrind --cache-sim=no counts instructions (Ir, user mode); dhat counts heap blocks and
// bytes.
// sblist (the S-B list). url-new.js dump on node and on ep9rt; the list keeps the lines that both
// parse to the same href; the dropped lines are counted (their line numbers go to the JSON).
// cells (aim S-B and the boundary workloads). A cell is an engine and a mode of url-new.js.
// First the --expect-from engine's check run of each mode writes <work>/expected-<mode>.txt
// (the --expect-stdout file); then every run, the check run of each cell and every round, must
// print that text (after CRLF -> LF and a trim: the ep9-bench rule), else the cell is REFUSED
// and has no number. A round runs every cell once; the cell order rotates by one per round.
// --engine-modes NAME=MODE,... (R39 ticket A-1): that engine runs only these modes of --modes (an
// engine without it runs all of them), so cells that one engine cannot run (the modes s1-s4 need
// ep9rt --features url-bench) stay in the same paired run. The --expect-from engine runs every
// mode.
// summary. Every number with its interval and the label "provisional (no gate host)": per set the
// median of the paired ratios t(ep9_url) / t(ada) with the order-statistic 95% interval and the
// IQR void rule (stats.mjs verdict) against 1.10; the per-round geomean of the sets (the
// tools/bench/cross/exit2.mjs form) against 1.00 (no S-A word when the 2 sides' ok/hrefbytes
// differ on a set); S-B t(ep9rt) / t(node --jitless) against 1.00 and t(ep9rt) / t(node); the
// boundary workloads (end-to-end URL-class timings; the steps are API differences); the counts;
// the A-1 split (--split: a cells run with the modes s1-s4 and j1-j5 of url-new.js; R39 ticket
// A-1): the R38 10.3 steps, the JS twins and the closure check, from per-round paired values;
// the A-2 residual (--residual: a cells run that also holds the modes j6-j16; R39 ticket A-2; the
// probe job passes the same file to --split and --residual): the parts U1, U2, U5, I, I0, X, N
// and L of the A-1 residual, the A-2 closure pred2 / href, and the twin bounds of the 3 class
// changes with their P2 words; the A-2 classes read (--classes: a cells run of the url.js variants
// v0..vN, each kind given by --variant-kind vK=KIND; R39 ticket A-2 phase P2): per change the
// falls of the API steps against the twin bounds (the d words), K1, K2 and the keep word, the
// total, S-B per variant and its fall; the A-3 read (--vm: a cells run of the engine variants
// v0..vN, ep9rt --features url-bench builds of the A-3 commits, each kind given by --variant-kind
// vK=KIND, KIND B-1, B-2 or fix; R39 ticket A-3; README "The A-3 boundary VM read"): share9 = s4 -
// s4n on v0 (the cost of the 9 numbers), per change the falls of the cells, d = href fall - share9
// for B-1, K1 (the target cell falls: B-1 href, B-2 s4n), K2 (no API cell rises, paired) and the
// keep word, the total (the ticket word) and its net d, S-B per variant and its fall. --classes
// and --vm are 2 reads: a summary takes one of them.
// Route URL-PARSE-SPEED adds its done line: S-A' (the block of ada-4.1.1, BAR_COMPARATOR) gets
// the bar word (every set median and the geomean median at most 1.00) next to the S-A aim word,
// which stays as information; S-C gets the ds4 word (ep9_url heap blocks per entry at most
// ada-4.1.1's). The aims and the bar are words, never a gate.
//
// Exit status: 0 done; 1 a run failed or was refused (the JSON is still written when it can be);
// 2 usage error. Tests: node --test tools/url-ref/speed.test.mjs
import { spawn, spawnSync } from "node:child_process";
import { closeSync, mkdirSync, openSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

import { geomean, median, medianRanks, sorted, verdict } from "../bench/lib/stats.mjs";

export const SCHEMA = "ep9-urlspeed/v1";
export const LABEL = "provisional (no gate host)";
/** The untimed passes after the check pass in a timed run (sa). */
export const WARMUP_PASSES = 1;
/** S-A: a set's ratio against this is the "no set above" half of the aim. */
export const SA_SET_LINE = 1.1;
/** S-A geomean and S-B: the aim line. */
export const AIM_LINE = 1.0;
/** S-A' (route URL-PARSE-SPEED, the owner bar of 2026-12-15): ep9_url against this side. The bar
 * is met when every set median and the geomean median of t(ep9_url) / t(ada 4.1.1) are at most
 * BAR_LINE; with the S-C word of BAR_SC_SET it is the done line of the route (on both hosts). The
 * S-A aim against ada 4.0.0 (R38 section 10.1) is still printed, as information. */
export const BAR_COMPARATOR = "ada-4.1.1";
export const BAR_LINE = 1.0;
/** S-C under the route's done line: ep9_url heap blocks per entry at most BAR_COMPARATOR's on this set. */
export const BAR_SC_SET = "ds4";
/** The boundary modes of url-new.js, in step order. */
export const MODES = ["loop", "canparse", "new", "href"];
/** The modes of the A-1 split (R39 ticket A-1; url-new.js header): s1-s4 the R38 10.3 steps
 * (ep9rt --features url-bench only), j1-j5 the JS twins. */
export const SPLIT_MODES = ["s1", "s2", "s3", "s4", "j1", "j2", "j3", "j4", "j5"];
/** The split modes that need the bench host functions (an engine with no bench global exits 2). */
export const STEP_MODES = ["s1", "s2", "s3", "s4"];
/** The modes of the A-2 probes (R39 ticket A-2; url-new.js header; README "The A-2 residual and
 * class reads"). */
export const A2_MODES = ["j6", "j7", "j8", "j9", "j10", "j11", "j12", "j13", "j14", "j15", "j16"];
/** The step of the A-3 read (R39 ticket A-3; url-new.js header; README "The A-3 boundary VM
 * read"): s4n = s4 without the 9 numbers (ep9rt --features url-bench only). */
export const A3_MODES = ["s4n"];
/** Every mode that needs the bench host functions (an engine with no bench global exits 2). */
export const BENCH_MODES = [...STEP_MODES, "j8", "j9", "j10", "j16", "s4n"];
/** Every mode that cells takes. */
export const ALL_MODES = [...MODES, ...SPLIT_MODES, ...A2_MODES, ...A3_MODES];
/** What each A-2 mode isolates (url-new.js header). */
export const A2_WHAT = {
  j6: "U1 = j6 - j1: a cold construct of a dictionary-mode class, against j1's IC hit",
  j7: "U2 = j7 - j3: a SLOW accessor get on a dictionary-mode prototype, against j3's GETTER hit",
  j8: "I = j8 - pred: the 4 parts (s4, j1, j4, j3) run together in one loop body",
  j9: "X = j9 - j8 - U1 - U2: U1 and U2 inside the one body, beyond their separate values",
  j10: "N = j10 - j9: what the real path does beyond the twins (a copy of url.js's S-B path); L = href - j10: the real URL beyond its copy",
  j11: "with j12, U5 = j11 - j12: the SLOW static get that the canparse cell pays",
  j12: "the fast base of U5",
  j13: "the C1 form of URLContext: C1 bound = j4 - j13",
  j14: "S-MIN construct: 1 private field, no brand, a new 12-field state in the C1 form; bound = j1 + j13 - j14 - loop",
  j15: "S-MIN getter: a try-wrapped #context get, an IC flag check, the href load; bound = j3 - j15",
  j16: "I0 = j16 - (s1 + net j1 + net j4 + net j3): I without the Rust parse and the href string",
};
/** What each split mode holds (url-new.js header; the steps: over the mode before it). */
export const SPLIT_WHAT = {
  s1: "host call, gives back its argument",
  s2: "+ string args, flatten, view, ASCII scan",
  s3: "+ ep9_url::parse",
  s4: "+ the 9 numbers and the href string",
  j1: "construct: 3 private fields + private method (brand) + #context set",
  j2: "the j1 class with public fields",
  j3: "the href getter (private method + 2 private gets) + checksum",
  j4: "URLContext: new object, 9 array loads + 10 named stores",
  j5: "an empty JS method call, 3 arguments",
};
/** The closure check of the A-1 split (R39 section 2.5, a G bound): pred / href within this. */
export const CLOSURE_BOUND = 0.05;
/** What each boundary step (the later mode - the earlier one) holds: an API difference, not a
 * component cost of R38 section 10.3 (url-new.js header). */
export const STEP_WHAT = {
  "loop>canparse": "call + view + can_parse",
  "canparse>new": "parse - can_parse + 9 numbers + href string + URL object",
  "new>href": "getter + checksum",
};

export class UsageError extends Error {}

// ---- tool output ----

/** The URLBENCH line of urlbench run or ada_ref bench (exactly one in `text`). */
export function parseBenchLine(text) {
  const lines = text.split("\n").filter((l) => l.startsWith("URLBENCH "));
  if (lines.length !== 1) throw new Error(`want 1 URLBENCH line, got ${lines.length}`);
  const out = {};
  for (const word of lines[0].slice("URLBENCH ".length).trim().split(/ +/)) {
    const eq = word.indexOf("=");
    if (eq < 1) throw new Error(`bad URLBENCH word ${JSON.stringify(word)}`);
    out[word.slice(0, eq)] = word.slice(eq + 1);
  }
  const keys = ["urls", "bytes", "passes", "warmup", "ok", "hrefbytes", "ns"];
  if (typeof out.impl !== "string" || !out.impl) throw new Error("URLBENCH line has no impl");
  for (const k of keys) {
    if (!/^\d+$/.test(out[k] ?? "")) throw new Error(`URLBENCH ${k} is not a count: ${out[k]}`);
    out[k] = Number(out[k]);
  }
  return out;
}

/** The ns of url-new.js (its stderr line). */
export function parseUrlNewNs(stderr) {
  const m = /^url-new ns=(\d+)$/m.exec(stderr);
  if (!m) throw new Error("no url-new ns= line on stderr");
  return Number(m[1]);
}

/** The Ir total of a cachegrind out file run with --cache-sim=no (its summary line). */
export function cachegrindIr(text) {
  const events = /^events:\s*(.+)$/m.exec(text);
  const summary = /^summary:\s*(.+)$/m.exec(text);
  if (!events || !summary) throw new Error("no events or summary line in the cachegrind out file");
  const at = events[1].trim().split(/\s+/).indexOf("Ir");
  const v = summary[1].trim().split(/\s+/)[at];
  if (at < 0 || !/^\d+$/.test(v ?? "")) throw new Error("no Ir count in the cachegrind summary");
  return Number(v);
}

/** The heap totals of a DHAT log: { bytes, blocks }. */
export function dhatTotals(text) {
  const m = /Total:\s+([\d,]+) bytes in ([\d,]+) blocks/.exec(text);
  if (!m) throw new Error("no 'Total: ... bytes in ... blocks' line in the DHAT log");
  return { bytes: Number(m[1].replaceAll(",", "")), blocks: Number(m[2].replaceAll(",", "")) };
}

/** The sets of urlbench sets (sets.tsv). */
export function readSets(dir) {
  const lines = readFileSync(path.join(dir, "sets.tsv"), "utf8").trim().split("\n");
  if (lines[0] !== "id\tfile\turls\tbytes\twith_base") throw new Error(`${dir}/sets.tsv: bad head line`);
  return lines.slice(1).map((l) => {
    const [id, file, urls, bytes, withBase] = l.split("\t");
    return { id, file: path.join(dir, file), urls: Number(urls), bytes: Number(bytes), withBase: Number(withBase) };
  });
}

// ---- order ----

export function rotate(xs, k) {
  const n = xs.length;
  const s = ((k % n) + n) % n;
  return [...xs.slice(s), ...xs.slice(0, s)];
}

/** The sa run order: rounds x sets x sides (header). */
export function saSchedule(setIds, sides, rounds) {
  const out = [];
  for (let r = 0; r < rounds; r++) {
    for (const set of rotate(setIds, r)) {
      const si = setIds.indexOf(set);
      for (const side of rotate(sides, r + si)) out.push({ round: r, set, side });
    }
  }
  return out;
}

/** The cells run order: rounds x cells, rotated by one per round. */
export function cellSchedule(cells, rounds) {
  const out = [];
  for (let r = 0; r < rounds; r++) for (const cell of rotate(cells, r)) out.push({ round: r, cell });
  return out;
}

export const passesFor = (parses, urls) => Math.max(1, Math.ceil(parses / urls));

/** The ep9-bench output rule: CRLF -> LF, then a trim. */
export const normalize = (s) => s.replaceAll("\r\n", "\n").trim();

// ---- runs ----

function run(argv, { stdin, stdout, cpu } = {}) {
  const cmd = cpu === undefined ? argv : ["taskset", "-c", String(cpu), ...argv];
  const inFd = stdin ? openSync(stdin, "r") : "ignore";
  const outFd = stdout ? openSync(stdout, "w") : "pipe";
  try {
    const r = spawnSync(cmd[0], cmd.slice(1).map(String), { stdio: [inFd, outFd, "pipe"], encoding: "utf8", maxBuffer: 1 << 28 });
    if (r.error) throw r.error;
    return { status: r.status, signal: r.signal, stdout: r.stdout ?? "", stderr: r.stderr ?? "" };
  } finally {
    if (typeof inFd === "number") closeSync(inFd);
    if (typeof outFd === "number") closeSync(outFd);
  }
}

function runAsync(argv, { stdin } = {}) {
  return new Promise((resolve, reject) => {
    const inFd = stdin ? openSync(stdin, "r") : "ignore";
    const child = spawn(argv[0], argv.slice(1).map(String), { stdio: [inFd, "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (d) => (stdout += d));
    child.stderr.on("data", (d) => (stderr += d));
    child.on("error", (e) => {
      if (typeof inFd === "number") closeSync(inFd);
      reject(e);
    });
    child.on("close", (status, signal) => {
      if (typeof inFd === "number") closeSync(inFd);
      resolve({ status, signal, stdout, stderr });
    });
  });
}

const tail = (s) => s.trim().split("\n").slice(-5).join(" | ");
const log = (s) => process.stderr.write(`speed: ${s}\n`);

function sides(o) {
  const out = [{ name: "ep9_url", argv: [o.ep9, "run"] }];
  for (const a of o.ada) {
    const eq = a.indexOf("=");
    if (eq < 1) throw new UsageError(`--ada wants NAME=PATH, got ${a}`);
    out.push({ name: a.slice(0, eq), argv: [a.slice(eq + 1), "bench"] });
  }
  return out;
}

function engines(o) {
  return o.engine.map((e) => {
    const eq = e.indexOf("=");
    if (eq < 1) throw new UsageError(`--engine wants NAME=CMD[,ARG...], got ${e}`);
    return { name: e.slice(0, eq), argv: e.slice(eq + 1).split(",") };
  });
}

// ---- sa ----

export function cmdSa(o) {
  const sets = readSets(o.sets);
  const sd = sides(o);
  const total = o.warmupRounds + o.rounds;
  const plan = saSchedule(sets.map((s) => s.id), sd.map((s) => s.name), total);
  const samples = [];
  let last = -1;
  for (const p of plan) {
    if (p.round !== last) {
      last = p.round;
      log(`sa round ${p.round + 1}/${total}${p.round < o.warmupRounds ? " (warm-up)" : ""}`);
    }
    const set = sets.find((s) => s.id === p.set);
    const side = sd.find((s) => s.name === p.side);
    const passes = passesFor(o.parses, set.urls);
    const r = run([...side.argv, passes, WARMUP_PASSES], { stdin: set.file, cpu: o.cpu });
    if (r.status !== 0) throw new Error(`sa: ${side.name} on ${set.id} exited ${r.status ?? r.signal}: ${tail(r.stderr)}`);
    const b = parseBenchLine(r.stdout);
    if (b.urls !== set.urls || b.passes !== passes) throw new Error(`sa: ${side.name} on ${set.id}: urls ${b.urls} passes ${b.passes}, want ${set.urls} ${passes}`);
    const simd = /^SIMD-REPORT-URL .*$/m.exec(r.stderr);
    // The URLBENCH word warmup (the warm-up passes) is not the warm-up round flag.
    const { warmup: warmupPasses, ...bench } = b;
    samples.push({ round: p.round, warmup: p.round < o.warmupRounds, set: set.id, side: side.name, ...bench, warmup_passes: warmupPasses, simd: simd ? simd[0] : null });
  }
  return {
    schema: SCHEMA,
    kind: "sa",
    sets: sets.map(({ file, ...s }) => ({ ...s, file: path.basename(file) })),
    sides: sd.map((s) => s.name),
    rounds: o.rounds,
    warmup_rounds: o.warmupRounds,
    parses: o.parses,
    warmup_passes: WARMUP_PASSES,
    cpu: o.cpu ?? null,
    samples,
  };
}

// ---- counts ----

export async function cmdCounts(o) {
  if (o.tool !== "cachegrind" && o.tool !== "dhat") throw new UsageError("--tool must be cachegrind or dhat");
  const sets = readSets(o.sets);
  const sd = sides(o);
  mkdirSync(o.work, { recursive: true });
  const jobs = [];
  for (const set of sets) {
    for (const side of sd) {
      const a = passesFor(o.parses, set.urls);
      for (const passes of [a, 2 * a]) jobs.push({ set, side, a, passes });
    }
  }
  const results = new Array(jobs.length);
  let next = 0;
  async function worker() {
    while (next < jobs.length) {
      const i = next++;
      const j = jobs[i];
      const base = path.join(o.work, `${o.tool}-${j.set.id}-${j.side.name}-${j.passes}`);
      const tool = o.tool === "cachegrind" ? ["--tool=cachegrind", "--cache-sim=no", `--cachegrind-out-file=${base}.out`] : ["--tool=dhat", `--dhat-out-file=${base}.json`];
      const r = await runAsync([o.valgrind, ...tool, `--log-file=${base}.log`, ...j.side.argv, j.passes, 0], { stdin: j.set.file });
      if (r.status !== 0) throw new Error(`${o.tool}: ${j.side.name} on ${j.set.id} (${j.passes} passes) exited ${r.status ?? r.signal}: ${tail(r.stderr)}`);
      const b = parseBenchLine(r.stdout);
      const count = o.tool === "cachegrind" ? { ir: cachegrindIr(readFileSync(`${base}.out`, "utf8")) } : dhatTotals(readFileSync(`${base}.log`, "utf8"));
      results[i] = { ...count, ok: b.ok, hrefbytes: b.hrefbytes };
      log(`${o.tool} ${j.set.id} ${j.side.name} ${j.passes} passes: done`);
    }
  }
  await Promise.all(Array.from({ length: Math.max(1, o.jobs) }, worker));
  const rows = [];
  for (let i = 0; i < jobs.length; i += 2) {
    const { set, side, a } = jobs[i];
    const [lo, hi] = [results[i], results[i + 1]];
    const n = a * set.urls;
    const row = { set: set.id, side: side.name, a, urls: set.urls, bytes: set.bytes, ok: lo.ok, hrefbytes: lo.hrefbytes, at_a: lo, at_2a: hi };
    if (o.tool === "cachegrind") {
      row.ir_per_entry = (hi.ir - lo.ir) / n;
      row.ir_per_byte = (hi.ir - lo.ir) / (a * set.bytes);
    } else {
      row.blocks_per_entry = (hi.blocks - lo.blocks) / n;
      row.bytes_per_entry = (hi.bytes - lo.bytes) / n;
    }
    rows.push(row);
  }
  return { schema: SCHEMA, kind: o.tool, parses: o.parses, rows };
}

// ---- sblist ----

/** The S-B list from the list and the 2 dumps (header). */
export function sbFilter(lines, nodeDump, ep9Dump) {
  if (nodeDump.length !== lines.length || ep9Dump.length !== lines.length) {
    throw new Error(`dump lengths ${nodeDump.length} (node) and ${ep9Dump.length} (ep9rt), want ${lines.length}`);
  }
  const kept = [];
  const drop = { fail_node: [], fail_ep9rt_only: [], differ: [] };
  for (let i = 0; i < lines.length; i++) {
    if (nodeDump[i] === "fail") drop.fail_node.push(i + 1);
    else if (ep9Dump[i] === "fail") drop.fail_ep9rt_only.push(i + 1);
    else if (nodeDump[i] !== ep9Dump[i]) drop.differ.push(i + 1);
    else kept.push(lines[i]);
  }
  return { kept, drop };
}

const nonEmptyLines = (text) => text.split("\n").filter((s) => s !== "");

export function cmdSblist(o) {
  mkdirSync(o.work, { recursive: true });
  const lines = nonEmptyLines(readFileSync(o.list, "utf8"));
  const dumps = {};
  for (const [name, argv] of [["node", [o.node]], ["ep9rt", [o.ep9rt]]]) {
    const out = path.join(o.work, `dump-${name}.txt`);
    const r = run([...argv, o.script, o.list, "dump"], { stdout: out });
    if (r.status !== 0) throw new Error(`sblist: ${name} dump exited ${r.status ?? r.signal}: ${tail(r.stderr)}`);
    dumps[name] = readFileSync(out, "utf8").split("\n");
    if (dumps[name].at(-1) === "") dumps[name].pop();
  }
  const { kept, drop } = sbFilter(lines, dumps.node, dumps.ep9rt);
  writeFileSync(o.outList, kept.join("\n") + "\n");
  return {
    schema: SCHEMA,
    kind: "sblist",
    urls: lines.length,
    kept: kept.length,
    dropped: { fail_node: drop.fail_node.length, fail_ep9rt_only: drop.fail_ep9rt_only.length, differ: drop.differ.length },
    dropped_lines: drop,
  };
}

// ---- cells ----

/** --engine-modes NAME=MODE[,MODE...]: { name: [modes] } (header). */
export function engineModesOf(o, eng) {
  const out = {};
  for (const x of o.engineModes ?? []) {
    const eq = x.indexOf("=");
    if (eq < 1) throw new UsageError(`--engine-modes wants NAME=MODE[,MODE...], got ${x}`);
    const name = x.slice(0, eq);
    const modes = x.slice(eq + 1).split(",");
    if (!eng.some((e) => e.name === name)) throw new UsageError(`--engine-modes ${name} is not an --engine`);
    if (name in out) throw new UsageError(`--engine-modes ${name} is given twice`);
    for (const m of modes) if (!o.modes.includes(m)) throw new UsageError(`--engine-modes ${name}: mode ${m} is not in --modes`);
    out[name] = modes;
  }
  if (o.expectFrom in out && o.modes.some((m) => !out[o.expectFrom].includes(m))) {
    throw new UsageError(`--expect-from ${o.expectFrom} must run every mode of --modes (its check runs give the expected lines)`);
  }
  return out;
}

export function cmdCells(o) {
  mkdirSync(o.work, { recursive: true });
  const eng = engines(o);
  const urls = nonEmptyLines(readFileSync(o.list, "utf8")).length;
  const from = eng.find((e) => e.name === o.expectFrom);
  if (!from) throw new UsageError(`--expect-from ${o.expectFrom} is not an --engine`);
  for (const m of o.modes) if (!ALL_MODES.includes(m)) throw new UsageError(`unknown mode ${m}`);
  const engineModes = engineModesOf(o, eng);
  const runs = (e, mode) => !(e.name in engineModes) || engineModes[e.name].includes(mode);
  const runCell = (e, mode) => run([...e.argv, o.script, o.list, mode, o.passes]);
  const expected = {};
  for (const mode of o.modes) {
    const r = runCell(from, mode);
    if (r.status !== 0) throw new Error(`cells: the check run of ${from.name} ${mode} exited ${r.status ?? r.signal}: ${tail(r.stderr)}`);
    expected[mode] = normalize(r.stdout);
    writeFileSync(path.join(o.work, `expected-${mode}.txt`), expected[mode] + "\n");
  }
  const cells = [];
  for (const e of eng) for (const mode of o.modes) if (runs(e, mode)) cells.push({ engine: e.name, mode });
  const refused = {};
  const failed = {};
  const check = (c, r, what) => {
    const key = `${c.engine} ${c.mode}`;
    if (r.status !== 0) failed[key] ??= `${what}: exit ${r.status ?? r.signal}: ${tail(r.stderr)}`;
    else if (normalize(r.stdout) !== expected[c.mode]) refused[key] ??= `${what}: printed ${JSON.stringify(normalize(r.stdout).slice(0, 200))}`;
    return !(key in refused || key in failed);
  };
  for (const c of cells) check(c, runCell(eng.find((e) => e.name === c.engine), c.mode), "check run");
  const total = o.warmupRounds + o.rounds;
  const samples = [];
  let last = -1;
  for (const { round, cell: c } of cellSchedule(cells, total)) {
    if (round !== last) {
      last = round;
      log(`cells round ${round + 1}/${total}${round < o.warmupRounds ? " (warm-up)" : ""}`);
    }
    const key = `${c.engine} ${c.mode}`;
    if (key in refused || key in failed) continue;
    const r = runCell(eng.find((e) => e.name === c.engine), c.mode);
    if (!check(c, r, `round ${round + 1}`)) continue;
    samples.push({ round, warmup: round < o.warmupRounds, engine: c.engine, mode: c.mode, ns: parseUrlNewNs(r.stderr) });
  }
  return {
    schema: SCHEMA,
    kind: "cells",
    urls,
    passes: o.passes,
    rounds: o.rounds,
    warmup_rounds: o.warmupRounds,
    engines: eng.map((e) => ({ name: e.name, argv: e.argv.map((a, i) => (i === 0 ? path.basename(a) : a)) })),
    modes: o.modes,
    engine_modes: engineModes,
    expect_from: o.expectFrom,
    expected,
    refused,
    failed,
    samples,
  };
}

// ---- analysis ----

/** Per-round values of one series: the measured samples of `pick`, in round order. */
function series(samples, pick, value) {
  return samples
    .filter((s) => !s.warmup && pick(s))
    .sort((a, b) => a.round - b.round)
    .map(value);
}

/** The order-statistic interval of the median of any sample (stats.mjs medianRanks). */
export function medianInterval(xs) {
  const s = sorted(xs);
  const ranks = medianRanks(s.length);
  return { n: s.length, median: median(s), interval: ranks && [s[ranks[0] - 1], s[ranks[1] - 1]] };
}

/** The outputs of an sa run: per set and side, each distinct ok/hrefbytes over every measured
 * sample (`value`, "<ok>/<hrefbytes>") with its rounds (the round field of the samples), in
 * round order. The S-A word guard (analyzeSa) and the CHECK block read only this. */
export function saOutputs(sa) {
  const out = {};
  for (const set of sa.sets) {
    out[set.id] = {};
    for (const side of sa.sides) {
      const by = new Map();
      for (const s of sa.samples.filter((x) => !x.warmup && x.set === set.id && x.side === side).sort((a, b) => a.round - b.round)) {
        const value = `${s.ok}/${s.hrefbytes}`;
        if (!by.has(value)) by.set(value, []);
        by.get(value).push(s.round);
      }
      out[set.id][side] = [...by].map(([value, rounds]) => ({ value, rounds }));
    }
  }
  return out;
}

/** True when `sides` do not all give one and the same ok/hrefbytes in every measured sample of
 * the set (a side with no measured sample differs too). */
export function outputsDiffer(outs, setId, sides) {
  const values = new Set(sides.flatMap((side) => outs[setId][side].map((o) => o.value)));
  return values.size !== 1 || sides.some((side) => outs[setId][side].length === 0);
}

/** Rounds as runs: [1, 2, 3, 5] -> "rounds 1-3,5"; [5] -> "round 5". */
export function roundsText(rounds) {
  const runs = [];
  for (const r of rounds) {
    const last = runs[runs.length - 1];
    if (last && r === last[1] + 1) last[1] = r;
    else runs.push([r, r]);
  }
  const text = runs.map(([a, b]) => (a === b ? `${a}` : `${a}-${b}`)).join(",");
  return `${rounds.length === 1 ? "round" : "rounds"} ${text}`;
}

/** The S-A reading of an sa run against one comparator side. A ratio is a same-work ratio only
 * when both sides give one equal ok/hrefbytes over every measured sample of the set (saOutputs,
 * outputsDiffer); else the set has outputs_differ and the word is "no word (outputs differ on
 * <set>: <a> vs <b>)", checked before the other rules of saWord. */
export function analyzeSa(sa, comparator) {
  const outs = saOutputs(sa);
  const per = sa.sets.map((set) => {
    const t = (side) => series(sa.samples, (s) => s.set === set.id && s.side === side, (s) => s.ns / (s.passes * s.urls));
    const ep9 = t("ep9_url");
    const ada = t(comparator);
    if (ep9.length !== sa.rounds || ada.length !== sa.rounds) throw new Error(`analyzeSa: ${set.id} has ${ep9.length} and ${ada.length} of ${sa.rounds} rounds`);
    const [a, b] = ["ep9_url", comparator].map((side) => outs[set.id][side].map((o) => o.value));
    const differ = outputsDiffer(outs, set.id, ["ep9_url", comparator]);
    return { set: set.id, ratios: ep9.map((x, r) => x / ada[r]), v: verdict(ep9.map((x, r) => x / ada[r]), SA_SET_LINE), differ: differ ? `${a.join(",")} vs ${b.join(",")}` : null };
  });
  const perRound = per[0].ratios.map((_, r) => geomean(per.map((p) => p.ratios[r])));
  const geo = verdict(perRound, AIM_LINE);
  const differ = per.filter((p) => p.differ).map((p) => `${p.set}: ${p.differ}`);
  const word = differ.length ? `no word (outputs differ on ${differ.join("; ")})` : saWord(geo, per.map((p) => p.v));
  return { comparator, sets: per.map(({ set, v, differ: d }) => ({ set, ...v, outputs_differ: d !== null })), geomean: geo, geomean_of_medians: geomean(per.map((p) => p.v.median)), word };
}

/** The S-A word: met when the geomean is below 1.00 and every set below 1.10 (whole intervals). */
export function saWord(geo, sets) {
  const all = [geo, ...sets];
  if (all.some((v) => v.side === "insufficient data")) return "no word (too few rounds)";
  if (all.some((v) => v.void)) return "no word (void: IQR above 5%, the host was not quiet)";
  if (geo.side === "above" || sets.some((v) => v.side === "above")) return "aim not met";
  if (geo.side === "below" && sets.every((v) => v.side === "below")) return "aim met";
  return "marginal (an interval contains its aim line)";
}

/** The S-A' bar word of an analyzeSa reading (BAR_COMPARATOR): "bar met" when every set median
 * and the geomean median (of the per-round geomeans) are at most BAR_LINE, else "bar not met";
 * "no bar word (outputs differ ...)" when the 2 sides' ok/hrefbytes differ on a set (the same
 * guard as the S-A word: a ratio of unequal work is no ratio). Medians only: no interval rule. */
export function barWord(a) {
  const differ = a.sets.filter((s) => s.outputs_differ).map((s) => s.set);
  if (differ.length) return `no bar word (outputs differ on ${differ.join(", ")})`;
  const met = a.sets.every((s) => s.median <= BAR_LINE) && a.geomean.median <= BAR_LINE;
  return met ? "bar met" : "bar not met";
}

/** The S-C word of the route's done line from the dhat rows: "met" when ep9_url's heap blocks per
 * entry on BAR_SC_SET are at most BAR_COMPARATOR's, else "not met"; null when a side has no row. */
export function scBarWord(rows) {
  const ep9 = rows.find((r) => r.set === BAR_SC_SET && r.side === "ep9_url");
  const ada = rows.find((r) => r.set === BAR_SC_SET && r.side === BAR_COMPARATOR);
  if (!ep9 || !ada) return null;
  return { set: BAR_SC_SET, ep9_url: ep9.blocks_per_entry, [BAR_COMPARATOR]: ada.blocks_per_entry, word: ep9.blocks_per_entry <= ada.blocks_per_entry ? "met" : "not met" };
}

/** The word of one ratio against its aim line (S-B). */
export function aimWord(v) {
  if (v.side === "insufficient data") return "no word (too few rounds)";
  if (v.void) return "no word (void: IQR above 5%, the host was not quiet)";
  return v.side === "below" ? "aim met" : v.side === "above" ? "aim not met" : "marginal (the interval contains the aim line)";
}

/** Medians per side and set: ns per URL and per byte (the check values: saOutputs). */
export function saTimes(sa) {
  const out = {};
  for (const set of sa.sets) {
    out[set.id] = {};
    for (const side of sa.sides) {
      const xs = sa.samples.filter((s) => !s.warmup && s.set === set.id && s.side === side);
      out[set.id][side] = {
        ns_per_url: median(xs.map((s) => s.ns / (s.passes * s.urls))),
        ns_per_byte: median(xs.map((s) => s.ns / (s.passes * s.bytes))),
      };
    }
  }
  return out;
}

/** The harness work per entry of the 2 S-A loops (the S-A note of the summary): the C loop
 * (tools/url-ref/ada_ref.c bench_pass, through src/ada_c.cpp of ada 4.0.0 and 4.1.1, where these
 * 5 functions are the same) and the Rust loop (crates/ep9_url/examples/urlbench.rs parse_entry). */
export const SA_HARNESS = [
  "  harness work per entry of each timed loop (ada: tools/url-ref/ada_ref.c bench_pass over ada's C API, src/ada_c.cpp; ep9_url: crates/ep9_url/examples/urlbench.rs parse_entry):",
  "    ada      ada_parse = one new ada::result (C++17: allocated before the parse) holding ada::parse(input); with a base, ada_parse_with_base: ada::parse(base) by value, then one new ada::result holding ada::parse(input, &base) (a failed base: one new ada::result copy of it), the base freed on return; then ada_is_valid, ada_get_href (checks valid again), ada_free = delete; ada.o and ada_ref.o built apart (no LTO): each call is a real call",
  "    ep9_url  ep9_url::parse(input) by value; with a base, ep9_url::parse(base), then ep9_url::parse(input, Some(&base)) (a failed base: its Err), the base dropped before the Box; then one Box::new(result) under black_box (after the parse: the result is moved in), one Result read (ok, and the href length from as_bytes), the drop of the Box",
  "  harness work is close, not equal; the C side makes 2 more API calls per entry (ada_is_valid, ada_get_href; ep9_url reads the Result once); the read row states it",
];

/** The ns per URL of one cell, per measured round in round order; null when the cell is refused
 * or failed, or has not every measured round (the cells rule of the header). */
export function cellSeries(cells, engine, m) {
  const key = `${engine} ${m}`;
  if (key in (cells.refused ?? {}) || key in (cells.failed ?? {})) return null;
  const xs = series(cells.samples, (s) => s.engine === engine && s.mode === m, (s) => s.ns / (cells.passes * cells.urls));
  return xs.length === cells.rounds ? xs : null;
}

/** The cells reading: ns per URL per cell, the ratios of `subject` to each other engine in
 * `mode`, and the boundary steps of `stepEngine` (ns per URL; consecutive MODES). A cell that
 * is refused or failed, or that has not every measured round, has no number: it is in none of
 * the 3 (the header's rule). */
export function analyzeCells(cells, { subject, mode, stepEngine } = {}) {
  const t = (engine, m) => cellSeries(cells, engine, m);
  const perCell = [];
  for (const e of cells.engines) {
    for (const m of cells.modes) {
      const xs = t(e.name, m);
      if (xs) perCell.push({ engine: e.name, mode: m, ns_per_url: medianInterval(xs) });
    }
  }
  const ratios = [];
  if (subject && mode) {
    const a = t(subject, mode);
    for (const e of cells.engines) {
      if (e.name === subject) continue;
      const b = t(e.name, mode);
      if (a && b) ratios.push({ comparator: e.name, ...verdict(a.map((x, r) => x / b[r]), AIM_LINE) });
    }
  }
  const steps = [];
  if (stepEngine) {
    const ms = MODES.filter((m) => cells.modes.includes(m));
    for (let i = 1; i < ms.length; i++) {
      const hi = t(stepEngine, ms[i]);
      const lo = t(stepEngine, ms[i - 1]);
      if (hi && lo) steps.push({ from: ms[i - 1], to: ms[i], ...medianInterval(hi.map((x, r) => x - lo[r])) });
    }
  }
  return { perCell, ratios, steps };
}

/** The word of the closure check (R39 section 2.5): pred / href against 1 +- CLOSURE_BOUND. */
export function closureWord(v) {
  const lo = 1 - CLOSURE_BOUND;
  const hi = 1 + CLOSURE_BOUND;
  const band = `${lo.toFixed(2)}-${hi.toFixed(2)}`;
  if (v.side === "insufficient data") return "no word (too few rounds)";
  if (v.void) return "no word (void: IQR above 5%, the host was not quiet)";
  if (v.median < lo || v.median > hi) return `fails (the median is outside ${band})`;
  if (v.interval[0] >= lo && v.interval[1] <= hi) return `holds (within ${Math.round(CLOSURE_BOUND * 100)}%)`;
  return `marginal (an interval end is outside ${band})`;
}

/** The raw ns of one cell of a split run, one value per measured round, in round order (index 0 =
 * the first measured round); null when the cell is refused or failed, or when a measured round
 * has no sample or more than one. So analyzeSplit pairs the cells of a round by the round id of
 * each sample, not by its place in a list (cmdCells writes each measured round of a cell once). */
export function splitSeries(cells, engine, m) {
  const key = `${engine} ${m}`;
  if (key in (cells.refused ?? {}) || key in (cells.failed ?? {})) return null;
  if (!(cells.rounds > 0)) return null;
  const w = cells.warmup_rounds ?? 0;
  const out = new Array(cells.rounds).fill(null);
  for (const s of cells.samples) {
    if (s.warmup || s.engine !== engine || s.mode !== m) continue;
    const i = s.round - w;
    if (!Number.isInteger(i) || i < 0 || i >= cells.rounds || out[i] !== null) return null;
    out[i] = s.ns;
  }
  return out.every((x) => x !== null) ? out : null;
}

/** The words of the A-1 split block for the 2 derived numbers that are not exact (README "The
 * A-1 split"): what step 1 and the host part hold besides the host call, and what the node
 * residual holds besides node's host part. */
export const SPLIT_NOTES = {
  body: "step 1 and host also hold the loop-body difference of s1-s4 to loop (a `!== undefined` compare and `sum++` in place of `.length` and `sum +=`: a few interpreter steps, G); j5 has the body of s1, so it is in net j5 too and s1 - j5 holds none of it",
  node: "the twins copy ep9's lib/url.js; node's own URL constructor also calls markTransferMode(this) and fills its URLContext from the binding's Uint32Array with the URL's own numbers, so the residual holds that JS too: not node's host part alone (G: at least node's host part, so ep9rt - it is a lower bound of the host gap)",
};

/** The A-1 split reading of a cells run (R39 ticket A-1; README "The A-1 split"). Every derived
 * value is per round, from the raw ns of the cells of that round (paired by round id, the
 * splitSeries rule), then its median and 95% interval (medianInterval) or its verdict
 * (stats.mjs). Sums, differences and ratios are taken on the raw ns; a value in ns per URL is
 * divided by passes x urls once, at the end (so a closure ratio is the quotient of 2 raw sums). A
 * cell with no number makes each value that needs it null. */
export function analyzeSplit(cells, { subject = "ep9rt", comparator = "node-jitless", defaultEngine = "ep9rt-default" } = {}) {
  const t = (engine, m) => splitSeries(cells, engine, m);
  const per = cells.passes * cells.urls;
  const op = (f, ...xs) => (xs.every(Boolean) ? xs[0].map((_, r) => f(...xs.map((x) => x[r]))) : null);
  const mi = (xs) => (xs ? medianInterval(xs.map((x) => x / per)) : null);
  const minus = (a, b) => op((x, y) => x - y, a, b);
  const engineNames = cells.engines.map((e) => e.name);
  const perCell = [];
  for (const e of engineNames) {
    for (const m of cells.modes) {
      const xs = t(e, m);
      if (xs) perCell.push({ engine: e, mode: m, ns_per_url: mi(xs) });
    }
  }
  const S = (m) => t(subject, m);
  const C = (m) => t(comparator, m);
  const hrefMedian = S("href") ? mi(S("href")).median : null;
  const share = (v) => (v && hrefMedian ? v.median / hrefMedian : null);
  const stepDefs = [
    ["step 1", "loop", "s1", "host call (+ the loop-body difference: note)"],
    ["step 2", "s1", "s2", SPLIT_WHAT.s2],
    ["step 3", "s2", "s3", SPLIT_WHAT.s3],
    ["step 4", "s3", "s4", SPLIT_WHAT.s4],
    ["host", "loop", "s4", "host part of new URL (+ the body difference)"],
  ];
  const steps = stepDefs.map(([step, from, to, what]) => {
    const v = mi(minus(S(to), S(from)));
    return { step, from, to, what, v, share: share(v) };
  });
  const apiSteps = {};
  for (const e of [subject, comparator]) {
    apiSteps[e] = [["loop", "canparse"], ["canparse", "new"], ["new", "href"]].map(([from, to]) => ({ from, to, what: STEP_WHAT[`${from}>${to}`], v: mi(minus(t(e, to), t(e, from))) }));
  }
  const net = (get, m) => minus(get(m), get("loop"));
  const twins = ["j1", "j2", "j3", "j4", "j5"].map((m) => ({
    mode: m,
    what: SPLIT_WHAT[m],
    subject: mi(net(S, m)),
    comparator: mi(net(C, m)),
    gap: mi(minus(net(S, m), net(C, m))),
  }));
  const contrasts = {
    private_premium: { [subject]: mi(minus(S("j1"), S("j2"))), [comparator]: mi(minus(C("j1"), C("j2"))) },
    host_over_js: mi(minus(S("s1"), S("j5"))),
  };
  // node has no bench host function: the residual new - j1 - j4 + loop (D; SPLIT_NOTES.node).
  const nodeHostSeries = op((n, j1, j4, l) => n - j1 - j4 + l, C("new"), C("j1"), C("j4"), C("loop"));
  const nodeHost = mi(nodeHostSeries);
  const hostGap = mi(minus(minus(S("s4"), S("loop")), nodeHostSeries));
  // The closure: pred = s4 + (j1 - loop) + (j4 - loop) + (j3 - loop), per round, against href
  // (raw ns: pred / href is the quotient of 2 raw sums, so an exact 0.95 or 1.05 stays exact).
  const need = ["s4", "j1", "j4", "j3", "loop", "href"];
  const closureMissing = need.filter((m) => !S(m)).map((m) => `${subject} ${m}`);
  let closure = null;
  if (closureMissing.length === 0) {
    const pred = op((s4, j1, j4, j3, l) => s4 + (j1 - l) + (j4 - l) + (j3 - l), S("s4"), S("j1"), S("j4"), S("j3"), S("loop"));
    const v = verdict(op((p, h) => p / h, pred, S("href")), 1);
    closure = { ratio: v, residual: mi(minus(S("href"), pred)), word: closureWord(v) };
  }
  const predNew = op((s4, j1, j4, l) => s4 + (j1 - l) + (j4 - l), S("s4"), S("j1"), S("j4"), S("loop"));
  const closureNew = predNew && S("new") ? verdict(op((p, n) => p / n, predNew, S("new")), 1) : null;
  const defHref = t(defaultEngine, "href");
  const benchCheck = defHref && S("href") ? verdict(op((d, b) => d / b, defHref, S("href")), 1) : null;
  return { subject, comparator, defaultEngine, perCell, steps, apiSteps, twins, contrasts, nodeHost, hostGap, closure, closureMissing, closureNew, benchCheck };
}

/** The parts of the A-2 residual (README "The A-2 residual and class reads"): id, formula, what it
 * holds, and whether the comparator gets it too (it has no bench modes, so it has no pred). */
export const RESIDUAL_PARTS = [
  ["U1", "j6 - j1", "cold construct (dictionary-mode class)", true],
  ["U2", "j7 - j3", "SLOW accessor get (dictionary-mode prototype)", true],
  ["U5", "j11 - j12", "SLOW static get (dictionary-mode class)", true],
  ["I", "j8 - pred", "the 4 parts in one loop body", false],
  ["I0", "j16 - pred(s1)", "the same with bench.echo (no parse, no href)", false],
  ["X", "j9 - j8 - U1 - U2", "the 2 moves inside the one body, beyond U1+U2", false],
  ["N", "j10 - j9", "the copy of url.js's S-B path beyond the twins", false],
  ["L", "href - j10", "the real URL beyond its copy", false],
];
/** The class changes of A-2 phase P2, in their order, with the formulas of their twin bounds (ns
 * the change should take off the API steps new - canparse and href - new). */
export const BOUND_KINDS = {
  "F-1": { newc: "U1 - U5", hrefn: "U2" },
  C1: { newc: "j4 - j13", hrefn: null },
  "S-MIN": { newc: "j1 + j13 - j14 - loop", hrefn: "j3 - j15" },
};

/** The per-round raw ns of the A-2 terms of one engine (one value per measured round, the cells
 * paired by round id: splitSeries); a term is null when a cell it needs has no number. With l =
 * loop and pred = s4 + (j1 - l) + (j4 - l) + (j3 - l) (the A-1 closure), the terms telescope:
 * href - pred = I + U1 + U2 + X + N + L in each round. */
export function residualSeries(cells, engine) {
  const t = (m) => splitSeries(cells, engine, m);
  const op = (f, ...xs) => (xs.every(Boolean) ? xs[0].map((_, r) => f(...xs.map((x) => x[r]))) : null);
  const minus = (a, b) => op((x, y) => x - y, a, b);
  const [l, s1, s4, j1, j3, j4, j6, j7, j8, j9, j10, j11, j12, j13, j14, j15, j16, href] = ["loop", "s1", "s4", "j1", "j3", "j4", "j6", "j7", "j8", "j9", "j10", "j11", "j12", "j13", "j14", "j15", "j16", "href"].map(t);
  const pred = op((a, b, c, d, x) => a + (b - x) + (c - x) + (d - x), s4, j1, j4, j3, l);
  const pred1 = op((a, b, c, d, x) => a + (b - x) + (c - x) + (d - x), s1, j1, j4, j3, l);
  const U1 = minus(j6, j1);
  const U2 = minus(j7, j3);
  const U5 = minus(j11, j12);
  return {
    href,
    pred,
    U1,
    U2,
    U5,
    I: minus(j8, pred),
    I0: minus(j16, pred1),
    X: op((a, b, u1, u2) => a - b - u1 - u2, j9, j8, U1, U2),
    N: minus(j10, j9),
    L: minus(href, j10),
    pred2: op((a, u1, u2) => a + u1 + u2, j8, U1, U2),
    copy: j10,
    bounds: {
      "F-1": { newc: minus(U1, U5), hrefn: U2, new: U1, canparse: U5 },
      C1: { newc: minus(j4, j13), hrefn: null },
      "S-MIN": { newc: op((a, b, c, x) => a + b - c - x, j1, j13, j14, l), hrefn: minus(j3, j15) },
    },
  };
}

/** The P2 word of change `kind` on one host (the A-2 plan's P1 rule): "in" when one of its twin
 * bounds has a 95% interval whose lower end is above 0; else "no word" when a bound of the kind
 * has no number (a cell it needs has none) or no interval (fewer than 6 rounds); else "out" (each
 * bound has an interval, and none is above 0). The bounds of a kind are those of BOUND_KINDS that
 * have a formula: C1 has no href - new bound, so its null hrefn is not a missing one. */
export function takeWord(b, kind) {
  const f = BOUND_KINDS[kind];
  if (!f) throw new Error(`takeWord: unknown kind ${kind}`);
  const xs = Object.keys(f).filter((k) => f[k] != null).map((k) => b[k]);
  if (xs.some((v) => v?.interval && v.interval[0] > 0)) return "in";
  if (xs.some((v) => !v?.interval)) return "no word";
  return "out";
}

/** The A-2 residual reading of a probe cells run (R39 ticket A-2; README "The A-2 residual and
 * class reads"), with the rules of analyzeSplit: each value per round from the raw ns paired by
 * round id (residualSeries), divided by passes x urls once at the end; then its median and 95%
 * interval (medianInterval) or, for a ratio, its verdict. A value is null when a cell it needs has
 * no number. The A-2 closure: pred2 = j8 + (j6 - j1) + (j7 - j3) = pred + I + U1 + U2 per round,
 * against href; left over: href - pred2 = X + N + L. take: the P2 word of each change, from the
 * subject's bounds only (the comparator's bounds are information). */
export function analyzeResidual(cells, { subject = "ep9rt", comparator = "node-jitless" } = {}) {
  const per = cells.passes * cells.urls;
  const op = (f, ...xs) => (xs.every(Boolean) ? xs[0].map((_, r) => f(...xs.map((x) => x[r]))) : null);
  const mi = (xs) => (xs ? medianInterval(xs.map((x) => x / per)) : null);
  const S = residualSeries(cells, subject);
  const C = residualSeries(cells, comparator);
  const parts = RESIDUAL_PARTS.map(([id, formula, what, both]) => ({ id, formula, what, [subject]: mi(S[id]), ...(both ? { [comparator]: mi(C[id]) } : {}) }));
  const need = ["j8", "j6", "j1", "j7", "j3", "href"];
  const closure2Missing = need.filter((m) => !splitSeries(cells, subject, m)).map((m) => `${subject} ${m}`);
  let closure2 = null;
  if (closure2Missing.length === 0) {
    const v = verdict(op((p, h) => p / h, S.pred2, S.href), 1);
    closure2 = { ratio: v, residual: mi(op((h, p) => h - p, S.href, S.pred2)), word: closureWord(v) };
  }
  const copyCheck = S.copy && S.href ? verdict(op((c, h) => c / h, S.copy, S.href), 1) : null;
  const bounds = {};
  const take = {};
  for (const kind of Object.keys(BOUND_KINDS)) {
    bounds[kind] = {};
    for (const [engine, series] of [[subject, S], [comparator, C]]) {
      bounds[kind][engine] = Object.fromEntries(Object.entries(series.bounds[kind]).map(([k, xs]) => [k, mi(xs)]));
    }
    take[kind] = takeWord(bounds[kind][subject], kind);
  }
  return { subject, comparator, parts, closure2, closure2Missing, copyCheck, bounds, take };
}

/** The --variant-kind list of a classes read (`vK=KIND`) as an object { vK: KIND }. KIND is one
 * of BOUND_KINDS (F-1, C1, S-MIN) or several joined by "+" (a confirm variant); analyzeClasses
 * checks them against the run. */
export function parseVariantKinds(list = []) {
  const kinds = {};
  for (const s of list) {
    const m = /^(v\d+)=(\S+)$/.exec(s);
    if (!m) throw new UsageError(`--variant-kind wants vK=KIND, got ${s}`);
    if (m[1] in kinds) throw new UsageError(`--variant-kind ${m[1]} is given twice`);
    kinds[m[1]] = m[2];
  }
  return kinds;
}

/** The cells every variant runs in a classes read, and the 2 API steps of a change. */
export const CLASS_CELLS = ["loop", "canparse", "new", "href"];
export const CLASS_STEPS = [
  ["newc", "new - canparse"],
  ["hrefn", "href - new"],
];

/** The d word of one step of a change (README "The A-2 residual and class reads"): d = fall -
 * bound per round; "no bound" when the kind has no bound formula for the step, "no word" when a
 * cell has no number or the rounds give no interval, else met (median >= 0), short (median < 0
 * <= the upper end) or not met (the upper end < 0). */
export function dWord(d, hasFormula) {
  if (!hasFormula) return "no bound";
  if (!d?.interval) return "no word";
  if (d.median >= 0) return "met";
  return d.interval[1] >= 0 ? "short" : "not met";
}

/** The A-2 classes read of a cells run (R39 ticket A-2 phase P2; README "The A-2 residual and
 * class reads"). Engines v0..vN are ep9rt --features url-bench builds of url.js variants (v0 the
 * base, vk after the k-th kept change, `kinds` = { vk: KIND }); v0 also runs the twins (j1, j3,
 * j4, j6, j7, j11-j15), so each bound pairs with each fall by round. The rules of analyzeResidual:
 * each value per round from the raw ns paired by round id (splitSeries), divided by passes x urls
 * once at the end, then its median and 95% interval or its verdict. Per change k: the falls
 * v(k-1) - vk of the 2 API steps and the 4 cells, the bound of its kind (the formulas of
 * BOUND_KINDS on v0's twins; a "+" kind sums them per round), d = fall - bound and its word, K1
 * (the href fall's interval is above 0), K2 (no cell's median of vk is above the upper end of
 * v(k-1)'s interval) and the keep word. The total is the same from v0 to vN with every kind's
 * bounds summed per round. sb: href of each variant against the comparator; sbFall: href vN / v0
 * ("falls" when the interval's upper end is below 1); benchCheck: the default build's href / vN's
 * (information). The keep word is "revert" when K1 or K2 fails on the numbers there are (a cell
 * with no number does not hide a rise of another cell), "no word" when neither fails and one has
 * no number, else "keep". UsageError when the variant engines are not exactly v0..vN (N >= 1),
 * when v0 has a kind, when a vk (k >= 1) has none or an unknown one, or when a kind is in 2
 * variants (its bound would count twice in the total). */
export function analyzeClasses(cells, { kinds = {}, comparator = "node-jitless", defaultEngine = "ep9rt-default" } = {}) {
  const names = cells.engines.map((e) => e.name);
  const vs = names.filter((x) => /^v\d+$/.test(x));
  const want = vs.map((_, k) => `v${k}`);
  if (vs.length < 2 || !want.every((w) => vs.includes(w))) throw new UsageError(`the variant engines must be v0..vN with N >= 1, got ${vs.join(", ") || "none"}`);
  const N = vs.length - 1;
  if ("v0" in kinds) throw new UsageError("--variant-kind v0: v0 is the base url.js and has no kind");
  for (const v of Object.keys(kinds)) if (!want.includes(v)) throw new UsageError(`--variant-kind ${v}: not a variant engine of the run (v0..v${N})`);
  const kindOf = {};
  const seenIn = {};
  for (let k = 1; k <= N; k++) {
    const kind = kinds[`v${k}`];
    if (kind === undefined) throw new UsageError(`--variant-kind: v${k} has no kind`);
    const parts = kind.split("+");
    if (parts.some((p) => !(p in BOUND_KINDS)) || new Set(parts).size !== parts.length) {
      throw new UsageError(`--variant-kind v${k}=${kind}: a kind is ${Object.keys(BOUND_KINDS).join(", ")}, or several of them joined by + (no repeat)`);
    }
    for (const p of parts) {
      if (p in seenIn) throw new UsageError(`--variant-kind v${k}=${kind}: ${p} is also the kind of ${seenIn[p]} (one variant per change: the total would sum its bound twice)`);
      seenIn[p] = `v${k}`;
    }
    kindOf[`v${k}`] = parts;
  }
  const per = cells.passes * cells.urls;
  const t = (engine, m) => splitSeries(cells, engine, m);
  const op = (f, ...xs) => (xs.every(Boolean) ? xs[0].map((_, r) => f(...xs.map((x) => x[r]))) : null);
  const minus = (a, b) => op((x, y) => x - y, a, b);
  const mi = (xs) => (xs ? medianInterval(xs.map((x) => x / per)) : null);
  const stepSeries = (v) => ({
    newc: minus(t(v, "new"), t(v, "canparse")),
    hrefn: minus(t(v, "href"), t(v, "new")),
    new: minus(t(v, "new"), t(v, "loop")),
    canparse: minus(t(v, "canparse"), t(v, "loop")),
  });
  const twins = residualSeries(cells, "v0").bounds;
  // The bound of a list of kinds for one step: no formula in any of them -> no bound; a formula
  // whose series has no number -> null series (no word); else the per-round sum.
  const boundOf = (parts, step) => {
    const withF = parts.filter((p) => BOUND_KINDS[p][step] != null);
    if (withF.length === 0) return { formula: null, series: null };
    const xs = withF.map((p) => twins[p][step]);
    return { formula: withF.map((p) => BOUND_KINDS[p][step]).join(" + "), series: op((...ys) => ys.reduce((s, y) => s + y, 0), ...xs) };
  };
  const steps = {};
  for (const v of want) steps[v] = Object.fromEntries(Object.entries(stepSeries(v)).map(([k, xs]) => [k, mi(xs)]));
  const cellOf = {};
  for (const e of names) cellOf[e] = Object.fromEntries(cells.modes.map((m) => [m, mi(t(e, m))]));
  const change = (from, to, parts) => {
    const a = stepSeries(from);
    const b = stepSeries(to);
    const fall = {};
    for (const [s] of CLASS_STEPS) fall[s] = mi(minus(a[s], b[s]));
    for (const m of CLASS_CELLS) fall[m] = mi(minus(t(from, m), t(to, m)));
    const bound = {};
    const d = {};
    for (const [s] of CLASS_STEPS) {
      const bo = boundOf(parts, s);
      bound[s] = { formula: bo.formula, v: mi(bo.series) };
      const dv = mi(minus(minus(a[s], b[s]), bo.series));
      d[s] = { v: dv, word: dWord(dv, bo.formula != null) };
    }
    const hrefFall = fall.href;
    const K1 = hrefFall?.interval ? hrefFall.interval[0] > 0 : null;
    const rises = [];
    const missing = [];
    for (const m of CLASS_CELLS) {
      const p = cellOf[from][m];
      const c = cellOf[to][m];
      if (!p?.interval || !c) missing.push(m);
      else if (c.median > p.interval[1]) rises.push(m);
    }
    // A rise that is measured fails K2 even when another cell has no number.
    const K2 = rises.length ? false : missing.length ? null : true;
    const noNumber = [...(K1 === null ? ["href fall"] : []), ...missing];
    let word;
    if (K1 === false || K2 === false) {
      const failed = [...(K1 === false ? ["K1: the href fall's interval is not above 0"] : []), ...(K2 === false ? [`K2: ${rises.join(", ")} rose past v(k-1)'s interval`] : [])];
      word = `revert (K1 or K2 failed: ${failed.join("; ")}${noNumber.length ? `; no number or no interval for: ${noNumber.join(", ")}` : ""})`;
    } else if (K1 === null || K2 === null) word = `no word (no number or no interval for: ${noNumber.join(", ")})`;
    else word = "keep (K1, K2)";
    return { from, to, kind: parts.join("+"), fall, bound, d, K1, K2: { ok: K2, rises, missing }, word };
  };
  const changes = [];
  for (let k = 1; k <= N; k++) changes.push(change(`v${k - 1}`, `v${k}`, kindOf[`v${k}`]));
  const allKinds = want.slice(1).flatMap((v) => kindOf[v]);
  const total = change("v0", `v${N}`, allKinds);
  const href = (e) => t(e, "href");
  const sb = {};
  for (const v of want) sb[v] = href(v) && href(comparator) ? verdict(op((x, y) => x / y, href(v), href(comparator)), AIM_LINE) : null;
  const fallV = href(`v${N}`) && href("v0") ? verdict(op((x, y) => x / y, href(`v${N}`), href("v0")), 1) : null;
  const sbFall = fallV ? { ...fallV, word: fallV.interval ? (fallV.interval[1] < 1 ? "falls" : "does not fall") : "no word (too few rounds)" } : null;
  const benchCheck = href(defaultEngine) && href(`v${N}`) ? verdict(op((x, y) => x / y, href(defaultEngine), href(`v${N}`)), 1) : null;
  return { variants: want, kinds: { v0: "base", ...Object.fromEntries(Object.entries(kindOf).map(([v, p]) => [v, p.join("+")])) }, comparator, defaultEngine, cells: cellOf, steps, changes, total, sb, sbFall, benchCheck };
}

/** The kinds of an A-3 variant (R39 ticket A-3): the target cell of K1 (the cell whose fall the
 * change must show) and the bound of its d (B-1 only: the 9 numbers that it cuts, share9 on v0).
 * fix: a fix commit that changes engine code after B-2; it has no target and no bound (its
 * change is information) and counts in the total. */
export const VM_KINDS = {
  "B-1": { target: "href", bound: "s4 - s4n (v0)" },
  "B-2": { target: "s4n", bound: null },
  fix: { target: null, bound: null },
};
/** The cells every variant runs in an A-3 read, and the API cells of its K2. */
export const VM_CELLS = ["loop", "canparse", "new", "href", "s3", "s4", "s4n"];
export const VM_API = ["loop", "canparse", "new", "href"];

/** The A-3 read of a cells run (R39 ticket A-3; README "The A-3 boundary VM read"). Engines
 * v0..vN are ep9rt --features url-bench builds of the A-3 commits (v0 the base engine, vk after
 * the k-th commit of kind `kinds.vk`: B-1, B-2, fix, or a "+" join for a confirm variant). The
 * rules of analyzeClasses: each value per round from the raw ns paired by round id
 * (splitSeries), divided by passes x urls once at the end, then its median and 95% interval
 * (medianInterval) or its verdict (stats.mjs). share9 = s4 - s4n on v0 (the 9 numbers of the
 * base); hrefStep = s4n - s3 on v0 (information); numbers[vk] = s4 - s4n on vk. Per change k:
 * the fall v(k-1) - vk of each VM_CELLS cell; d = href fall - share9 when B-1 is a part (dWord),
 * else "no bound"; carry = href fall - s4 fall (information); K1: the fall of each part's target
 * cell has its interval above 0 (null with "information" for fix alone); K2: no VM_API cell has a
 * paired fall whose interval is wholly below 0 (a measured rise); the keep word ("revert" when K1
 * or K2 fails on the numbers there are, the A-2 rule). The total: the same from v0 to vN with
 * every part; its d is the ticket word; net.d = href fall - (share9 - numbers[vN]) (information).
 * sb, sbFall and benchCheck as analyzeClasses. UsageError when the variant engines are not
 * exactly v0..vN (N >= 1), when v0 has a kind, when a vk (k >= 1) has none or an unknown one
 * (VM_KINDS, "+" joins, no repeat), or when a kind other than fix is in 2 variants. */
export function analyzeVm(cells, { kinds = {}, comparator = "node-jitless", defaultEngine = "ep9rt-default" } = {}) {
  const names = cells.engines.map((e) => e.name);
  const vs = names.filter((x) => /^v\d+$/.test(x));
  const want = vs.map((_, k) => `v${k}`);
  if (vs.length < 2 || !want.every((w) => vs.includes(w))) throw new UsageError(`the variant engines must be v0..vN with N >= 1, got ${vs.join(", ") || "none"}`);
  const N = vs.length - 1;
  if ("v0" in kinds) throw new UsageError("--variant-kind v0: v0 is the base engine and has no kind");
  for (const v of Object.keys(kinds)) if (!want.includes(v)) throw new UsageError(`--variant-kind ${v}: not a variant engine of the run (v0..v${N})`);
  const kindOf = {};
  const seenIn = {};
  for (let k = 1; k <= N; k++) {
    const kind = kinds[`v${k}`];
    if (kind === undefined) throw new UsageError(`--variant-kind: v${k} has no kind`);
    const parts = kind.split("+");
    if (parts.some((p) => !(p in VM_KINDS)) || new Set(parts).size !== parts.length) {
      throw new UsageError(`--variant-kind v${k}=${kind}: a kind is ${Object.keys(VM_KINDS).join(", ")}, or several of them joined by + (no repeat)`);
    }
    for (const p of parts) {
      if (p === "fix") continue;
      if (p in seenIn) throw new UsageError(`--variant-kind v${k}=${kind}: ${p} is also the kind of ${seenIn[p]} (one variant per form: its words would read 2 changes)`);
      seenIn[p] = `v${k}`;
    }
    kindOf[`v${k}`] = parts;
  }
  const per = cells.passes * cells.urls;
  const t = (engine, m) => splitSeries(cells, engine, m);
  const op = (f, ...xs) => (xs.every(Boolean) ? xs[0].map((_, r) => f(...xs.map((x) => x[r]))) : null);
  const minus = (a, b) => op((x, y) => x - y, a, b);
  const mi = (xs) => (xs ? medianInterval(xs.map((x) => x / per)) : null);
  const share9S = minus(t("v0", "s4"), t("v0", "s4n"));
  const share9 = mi(share9S);
  const hrefStep = mi(minus(t("v0", "s4n"), t("v0", "s3")));
  const numbersS = Object.fromEntries(want.map((v) => [v, minus(t(v, "s4"), t(v, "s4n"))]));
  const numbers = Object.fromEntries(want.map((v) => [v, mi(numbersS[v])]));
  const cellOf = {};
  for (const e of names) cellOf[e] = Object.fromEntries(cells.modes.map((m) => [m, mi(t(e, m))]));
  const change = (from, to, parts) => {
    const fallS = Object.fromEntries(VM_CELLS.map((m) => [m, minus(t(from, m), t(to, m))]));
    const fall = Object.fromEntries(VM_CELLS.map((m) => [m, mi(fallS[m])]));
    const b1 = parts.includes("B-1");
    const dv = b1 ? mi(minus(fallS.href, share9S)) : null;
    const d = { v: dv, word: dWord(dv, b1) };
    const carry = mi(minus(fallS.href, fallS.s4));
    const targets = parts.map((p) => VM_KINDS[p].target).filter(Boolean);
    const k1 = targets.map((m) => (fall[m]?.interval ? fall[m].interval[0] > 0 : null));
    const info = targets.length === 0;
    const K1 = info ? null : k1.includes(false) ? false : k1.includes(null) ? null : true;
    const rises = [];
    const missing = [];
    for (const m of VM_API) {
      if (!fall[m]?.interval) missing.push(m);
      else if (fall[m].interval[1] < 0) rises.push(m);
    }
    // A rise that is measured fails K2 even when another cell has no number (the A-2 rule).
    const K2 = rises.length ? false : missing.length ? null : true;
    const noNumber = [...(!info && K1 === null ? targets.filter((m, i) => k1[i] === null).map((m) => `${m} fall`) : []), ...missing];
    let word;
    if (K1 === false || K2 === false) {
      const failed = [
        ...(K1 === false ? [`K1: the ${targets.filter((m, i) => k1[i] === false).join(", ")} fall's interval is not above 0`] : []),
        ...(K2 === false ? [`K2: ${rises.join(", ")} rose (the paired fall's interval is below 0)`] : []),
      ];
      word = `revert (K1 or K2 failed: ${failed.join("; ")}${noNumber.length ? `; no number or no interval for: ${noNumber.join(", ")}` : ""})`;
    } else if (info) word = "information (fix)";
    else if (K1 === null || K2 === null) word = `no word (no number or no interval for: ${noNumber.join(", ")})`;
    else word = "keep (K1, K2)";
    return { from, to, kind: parts.join("+"), fall, d, carry, numbers: numbers[to], K1: { ok: K1, targets, information: info }, K2: { ok: K2, rises, missing }, word, fallS };
  };
  const strip = ({ fallS: _f, ...c }) => c;
  const changes = [];
  for (let k = 1; k <= N; k++) changes.push(strip(change(`v${k - 1}`, `v${k}`, kindOf[`v${k}`])));
  const allParts = want.slice(1).flatMap((v) => kindOf[v]);
  const totalFull = change("v0", `v${N}`, [...new Set(allParts)]);
  const netV = allParts.includes("B-1") ? mi(minus(totalFull.fallS.href, minus(share9S, numbersS[`v${N}`]))) : null;
  const total = { ...strip(totalFull), net: { v: netV, word: dWord(netV, allParts.includes("B-1")) } };
  const href = (e) => t(e, "href");
  const sb = {};
  for (const v of want) sb[v] = href(v) && href(comparator) ? verdict(op((x, y) => x / y, href(v), href(comparator)), AIM_LINE) : null;
  const fallV = href(`v${N}`) && href("v0") ? verdict(op((x, y) => x / y, href(`v${N}`), href("v0")), 1) : null;
  const sbFall = fallV ? { ...fallV, word: fallV.interval ? (fallV.interval[1] < 1 ? "falls" : "does not fall") : "no word (too few rounds)" } : null;
  const benchCheck = href(defaultEngine) && href(`v${N}`) ? verdict(op((x, y) => x / y, href(defaultEngine), href(`v${N}`)), 1) : null;
  return {
    variants: want,
    kinds: { v0: "base", ...Object.fromEntries(Object.entries(kindOf).map(([v, p]) => [v, p.join("+")])) },
    comparator,
    defaultEngine,
    cells: cellOf,
    share9,
    hrefStep,
    numbers,
    changes,
    total,
    sb,
    sbFall,
    benchCheck,
  };
}

// ---- summary ----

const f4 = (x) => (x == null ? "-" : x.toFixed(4));
const f1 = (x) => (x == null ? "-" : x.toFixed(1));
const f3 = (x) => (x == null ? "-" : x.toFixed(3));
const iv = (v, f = f4) => (v.interval ? `[${f(v.interval[0])}-${f(v.interval[1])}]` : "[no interval]");
const ratioText = (v) => `${f4(v.median)} ${iv(v)} IQR ${v.iqrPct.toFixed(1)}%${v.void ? " VOID" : ""}`;

/** The text lines of the A-1 split block (summarize; the README "The A-1 split" form). */
export function splitLines(split, a) {
  const L = [];
  const cellText = (engine, m) => {
    const c = a.perCell.find((x) => x.engine === engine && x.mode === m);
    if (c) return `${f1(c.ns_per_url.median)} ${iv(c.ns_per_url, f1)}`;
    const em = split.engine_modes ?? {};
    if (!split.engines.some((e) => e.name === engine)) return "- (not an engine of the run)";
    if (engine in em && !em[engine].includes(m)) return BENCH_MODES.includes(m) ? "- (no bench host function in node)" : "- (not run)";
    return "no number (refused, failed or a round missing)";
  };
  const vText = (v) => (v ? `${f1(v.median)} ${iv(v, f1)}` : "-");
  const pct = (x) => (x == null ? "-" : `${(100 * x).toFixed(1)}%`);
  const engText = split.engines.map((e) => `${e.name} = ${e.argv.join(" ")}`).join("; ");
  L.push(`A-1 split (R39 ticket A-1; R38 10.3 steps, R39 2.5 twins): ns per URL, median [95% interval]; ${split.rounds} paired rounds (+${split.warmup_rounds} warm-up), ${split.passes} timed passes per run, ${split.urls} URLs; ${LABEL}`);
  L.push(`  engines: ${engText} (the builds: the meta lines)`);
  L.push(`  cells            ${a.subject.padEnd(30)} ${a.comparator}`);
  for (const m of split.modes) L.push(`    ${m.padEnd(14)} ${cellText(a.subject, m).padEnd(30)} ${cellText(a.comparator, m)}`);
  L.push(`  R38 steps (${a.subject})                                                ns, median [interval]   share of href (D)`);
  for (const s of a.steps) L.push(`    ${s.step.padEnd(7)} ${`${s.to} - ${s.from}`.padEnd(10)} ${s.what.padEnd(46)} ${vText(s.v).padEnd(23)} ${pct(s.share)}`);
  L.push(`    note: ${SPLIT_NOTES.body}`);
  L.push(`  JS twins, net = mode - loop: ${a.subject}; ${a.comparator}; ${a.subject} - ${a.comparator} (paired)`);
  for (const w of a.twins) L.push(`    ${w.mode}  ${vText(w.subject)}; ${vText(w.comparator)}; ${vText(w.gap)}  ${w.what}`);
  L.push(`  contrasts: j1 - j2 (private premium of construct) ${a.subject} ${vText(a.contrasts.private_premium[a.subject])}, ${a.comparator} ${vText(a.contrasts.private_premium[a.comparator])}; s1 - j5 (host call over a JS call) ${a.subject} ${vText(a.contrasts.host_over_js)}`);
  for (const e of [a.subject, a.comparator]) L.push(`  API steps (the boundary workload form), ${e}: ${a.apiSteps[e].map((s) => `${s.to} - ${s.from} ${vText(s.v)}`).join("; ")}`);
  L.push(`  node residual (D, not measured; not node's host part alone): ${a.comparator} new - j1 - j4 + loop = ${vText(a.nodeHost)}; ${a.subject} host part (s4 - loop) - it = ${vText(a.hostGap)}`);
  L.push(`    note: ${SPLIT_NOTES.node}`);
  const formula = "pred = s4 + (j1 - loop) + (j4 - loop) + (j3 - loop)";
  if (a.closure) {
    const c = a.closure;
    L.push(`  closure (href): ${formula}; pred / href = ${ratioText(c.ratio)}; residual href - pred = ${vText(c.residual)} ns; word: ${c.word} (${LABEL})`);
  } else {
    L.push(`  closure (href): ${formula}; no word (no number for: ${a.closureMissing.join(", ")})`);
  }
  L.push(`  closure (new, information): (s4 + (j1 - loop) + (j4 - loop)) / new = ${a.closureNew ? ratioText(a.closureNew) : "-"}`);
  L.push(`  bench build check: ${a.defaultEngine} href / ${a.subject} href = ${a.benchCheck ? ratioText(a.benchCheck) : "-"} (information)`);
  for (const [k, why] of Object.entries(split.refused ?? {})) L.push(`  REFUSED ${k}: ${why}`);
  for (const [k, why] of Object.entries(split.failed ?? {})) L.push(`  FAILED ${k}: ${why}`);
  return L;
}

/** The text lines of the A-2 residual block (summarize; the README "The A-2 residual and class
 * reads" form). The REFUSED and FAILED lines of the cells are in the A-1 split block of the same
 * run. */
export function residualLines(cells, a) {
  const L = [];
  const vText = (v) => (v ? `${f1(v.median)} ${iv(v, f1)}` : "-");
  const both = (b) => `${vText(b[a.subject])} (${a.comparator} ${vText(b[a.comparator])})`;
  L.push(`A-2 residual (R39 ticket A-2; README "The A-2 residual and class reads"): ns per URL, median [95% interval], paired by round; ${a.subject} (url-bench build); ${cells.rounds} paired rounds (+${cells.warmup_rounds} warm-up), ${cells.passes} timed passes per run, ${cells.urls} URLs; ${LABEL}`);
  for (const p of a.parts) {
    const c = a.comparator in p ? `${a.comparator} ${vText(p[a.comparator])}` : "";
    L.push(`  ${p.id.padEnd(3)} ${p.formula.padEnd(18)} ${p.what.padEnd(47)} ${vText(p[a.subject]).padEnd(24)} ${c}`.trimEnd());
  }
  L.push("  identity per round: href - pred = I + U1 + U2 + X + N + L, pred = s4 + (j1 - loop) + (j4 - loop) + (j3 - loop) (the A-1 closure); the medians need not add");
  const formula = "pred2 = j8 + (j6 - j1) + (j7 - j3)";
  if (a.closure2) {
    const c = a.closure2;
    L.push(`  closure (A-2): ${formula}; pred2 / href = ${ratioText(c.ratio)}; href - pred2 = ${vText(c.residual)} ns (= X + N + L per round); word: ${c.word}`);
  } else {
    L.push(`  closure (A-2): ${formula}; no word (no number for: ${a.closure2Missing.join(", ")})`);
  }
  L.push(`  copy check (information): j10 / href = ${a.copyCheck ? ratioText(a.copyCheck) : "-"}`);
  L.push(`  twin bounds (ns the change should take off each API step; ${a.comparator}'s value in brackets, information):`);
  for (const [kind, f] of Object.entries(BOUND_KINDS)) {
    const b = a.bounds[kind];
    const pick = (k) => ({ [a.subject]: b[a.subject][k], [a.comparator]: b[a.comparator][k] });
    let text = `new - canparse ${f.newc} = ${both(pick("newc"))}; href - new${f.hrefn ? ` ${f.hrefn} = ${both(pick("hrefn"))}` : ": none"}`;
    if (kind === "F-1") text += `; (new - loop U1 = ${both(pick("new"))}, canparse - loop U5 = ${both(pick("canparse"))})`;
    L.push(`    ${kind.padEnd(6)} ${text}   P2: ${a.take[kind]}`);
  }
  L.push('    rule: "in" on this host when a bound\'s 95% interval is above 0; P2 takes a change that is "in" on both hosts');
  return L;
}

/** The text lines of the A-2 classes block (summarize; the README "The A-2 residual and class
 * reads" form): the cells, the steps per variant, one block per change with its keep word, the
 * total, S-B per variant and its fall, the bench build check, the REFUSED and FAILED lines. */
export function classesLines(cells, a) {
  const L = [];
  const vText = (v) => (v ? `${f1(v.median)} ${iv(v, f1)}` : "-");
  const kindText = a.variants.map((v) => `${v} ${a.kinds[v]}`).join("; ");
  L.push(`A-2 classes (R39 ticket A-2; README "The A-2 residual and class reads"): ns per URL, median [95% interval], paired by round; ${cells.rounds} paired rounds (+${cells.warmup_rounds} warm-up), ${cells.passes} timed passes per run, ${cells.urls} URLs; ${LABEL}`);
  L.push(`  variants (ep9rt --features url-bench, one build per url.js): ${kindText}; ${a.comparator} and ${a.defaultEngine} as in the probe`);
  const engines = [...a.variants, a.comparator, a.defaultEngine].filter((e) => e in a.cells);
  L.push(`  cells            ${CLASS_CELLS.map((m) => m.padEnd(22)).join(" ")}`.trimEnd());
  for (const e of engines) L.push(`    ${e.padEnd(14)} ${CLASS_CELLS.map((m) => (cells.modes.includes(m) && a.cells[e][m] ? vText(a.cells[e][m]) : "-").padEnd(22)).join(" ")}`.trimEnd());
  const twinModes = cells.modes.filter((m) => !CLASS_CELLS.includes(m));
  if (twinModes.length) L.push(`  v0 twins: ${twinModes.map((m) => `${m} ${vText(a.cells.v0[m])}`).join("; ")}`);
  L.push("  steps per variant: new - canparse; href - new; (new - loop; canparse - loop)");
  for (const v of a.variants) L.push(`    ${v.padEnd(4)} ${vText(a.steps[v].newc)}; ${vText(a.steps[v].hrefn)}; (${vText(a.steps[v].new)}; ${vText(a.steps[v].canparse)})`);
  const changeLines = (c, head) => {
    L.push(head);
    for (const [s, label] of CLASS_STEPS) {
      const b = c.bound[s];
      const bt = b.formula ? `bound ${b.formula} = ${vText(b.v)}` : "no bound";
      L.push(`    ${label.padEnd(15)} fall ${vText(c.fall[s])} vs ${bt}; d = fall - bound ${vText(c.d[s].v)}: ${c.d[s].word}`);
    }
    L.push(`    cell falls (${c.from} - ${c.to}): ${CLASS_CELLS.map((m) => `${m} ${vText(c.fall[m])}`).join("; ")}`);
    L.push(`    K1 (the href fall's interval above 0): ${c.K1 === null ? "no word" : c.K1 ? "yes" : "no"}; K2 (no cell's median above ${c.from}'s interval): ${c.K2.ok === null ? `no word (${c.K2.missing.join(", ")})` : c.K2.ok ? "yes" : `no (${c.K2.rises.join(", ")}${c.K2.missing.length ? `; no number: ${c.K2.missing.join(", ")}` : ""})`}`);
  };
  a.changes.forEach((c) => {
    changeLines(c, `  change ${c.to} ${c.kind} (${c.from} -> ${c.to}):`);
    L.push(`    keep word: ${c.word}`);
  });
  changeLines(a.total, `  total ${a.total.from} -> ${a.total.to} (${a.total.kind}; the bounds summed per round; the ticket word):`);
  L.push(`  S-B ${a.variants.map((v) => `${v} / ${a.comparator} ${a.sb[v] ? ratioText(a.sb[v]) : "-"}`).join("; ")}`);
  L.push(`  S-B fall: href ${a.total.to} / href v0 = ${a.sbFall ? `${ratioText(a.sbFall)}; word: ${a.sbFall.word}` : "-"}`);
  L.push(`  bench build check: ${a.defaultEngine} href / ${a.total.to} href = ${a.benchCheck ? ratioText(a.benchCheck) : "-"} (information)`);
  L.push("  rule: keep a change when K1, K2, K3 (WPT url) and K4 (the VM tests) hold on both hosts; d words are information per change, the total's are the ticket word");
  for (const [k, why] of Object.entries(cells.refused ?? {})) L.push(`  REFUSED ${k}: ${why}`);
  for (const [k, why] of Object.entries(cells.failed ?? {})) L.push(`  FAILED ${k}: ${why}`);
  return L;
}

/** The text lines of the A-3 block (summarize; the README "The A-3 boundary VM read" form): the
 * head, share9 and the href step, one line per change with its keep word, the total with the
 * ticket word and net d, S-B per variant and its fall, the bench build check, the cells, the
 * REFUSED and FAILED lines. */
export function vmLines(cells, a) {
  const L = [];
  const vText = (v) => (v ? `${f1(v.median)} ${iv(v, f1)}` : "-");
  const m1 = (v) => (v ? f1(v.median) : "-");
  const k1Text = (c) => (c.K1.information ? "information" : c.K1.ok === null ? "no word" : c.K1.ok ? "yes" : "no");
  const k2Text = (c) => (c.K2.ok === null ? `no word (no number: ${c.K2.missing.join(", ")})` : c.K2.ok ? "ok" : `rose: ${c.K2.rises.join(", ")}${c.K2.missing.length ? `; no number: ${c.K2.missing.join(", ")}` : ""}`);
  L.push(`A-3 read (R39 ticket A-3; README "The A-3 boundary VM read"), ns per URL, median [95% interval], paired by round; ${LABEL}`);
  L.push(`  run: ${cells.rounds} paired rounds (+${cells.warmup_rounds} warm-up), ${cells.passes} timed passes per run, ${cells.urls} URLs; variants (ep9rt --features url-bench, one build per commit): ${a.variants.map((v) => `${v} ${a.kinds[v]}`).join("; ")}`);
  L.push(`  the 9 numbers on v0: share9 = s4 - s4n ${vText(a.share9)}; the href step s4n - s3 ${vText(a.hrefStep)} (information)`);
  const line = (c, head) => {
    const parts = c.kind.split("+");
    const t = [];
    if (parts.includes("B-1")) {
      t.push(`href fall ${vText(c.fall.href)} vs share9 ${m1(a.share9)}: d ${vText(c.d.v)} ${c.d.word}`);
      t.push(`s4 fall ${m1(c.fall.s4)}`, `numbers ${c.to} ${m1(c.numbers)}`, `carry ${m1(c.carry)}`);
    }
    if (parts.includes("B-2")) t.push(`s4n fall ${vText(c.fall.s4n)}`);
    if (!parts.includes("B-1")) t.push(`href fall ${vText(c.fall.href)}`);
    if (parts.includes("fix") && !parts.includes("B-2")) t.push(`s4n fall ${vText(c.fall.s4n)}`);
    L.push(`${head}: ${t.join("; ")}; K1 ${k1Text(c)}, K2 ${k2Text(c)}: ${c.word}`);
    L.push(`    cell falls (${c.from} - ${c.to}): ${VM_CELLS.map((m) => `${m} ${vText(c.fall[m])}`).join("; ")}`);
  };
  for (const c of a.changes) line(c, `  ${c.from} -> ${c.to} ${c.kind}`);
  const T = a.total;
  L.push(`  total ${T.from} -> ${T.to} (${T.kind}): href fall ${vText(T.fall.href)} vs share9 ${m1(a.share9)}: d ${vText(T.d.v)} ${T.d.word} (the ticket word); net d ${vText(T.net.v)} ${T.net.word} (information: share9 less the numbers of ${T.to}, ${m1(T.numbers)}); K1 ${k1Text(T)}, K2 ${k2Text(T)}: ${T.word}`);
  L.push(`    cell falls (${T.from} - ${T.to}): ${VM_CELLS.map((m) => `${m} ${vText(T.fall[m])}`).join("; ")}`);
  L.push(`  S-B ep9rt / ${a.comparator}: ${a.variants.map((v) => `${v} ${a.sb[v] ? ratioText(a.sb[v]) : "-"}`).join(", ")}; ${T.to} / v0 ${a.sbFall ? `${ratioText(a.sbFall)} ${a.sbFall.word}` : "-"}`);
  L.push(`  default build href / ${T.to} href ${a.benchCheck ? ratioText(a.benchCheck) : "-"} (information)`);
  const engines = [...a.variants, a.comparator, a.defaultEngine].filter((e) => e in a.cells);
  L.push(`  cells            ${VM_CELLS.map((m) => m.padEnd(22)).join(" ")}`.trimEnd());
  for (const e of engines) L.push(`    ${e.padEnd(14)} ${VM_CELLS.map((m) => (cells.modes.includes(m) && a.cells[e][m] ? vText(a.cells[e][m]) : "-").padEnd(22)).join(" ")}`.trimEnd());
  L.push(`  numbers per variant (s4 - s4n): ${a.variants.map((v) => `${v} ${vText(a.numbers[v])}`).join("; ")}`);
  L.push("  rule: keep a change when K1, K2, K3 (WPT url) and K4 (the VM tests) hold on both hosts; the total's d is the ticket word (met when its median is at least 0)");
  for (const [k, why] of Object.entries(cells.refused ?? {})) L.push(`  REFUSED ${k}: ${why}`);
  for (const [k, why] of Object.entries(cells.failed ?? {})) L.push(`  FAILED ${k}: ${why}`);
  return L;
}

export function summarize({ meta = [], sa, ir, dhat, sblist, sb, bw, split, residual, classes, vm, variantKind = [] }) {
  if (classes && vm) throw new UsageError("summary takes --classes or --vm, not both (2 reads; --variant-kind names the variants of one)");
  const L = [`URL-SPEED summary: research 38 section 10, phase U5c. Every number below: ${LABEL}.`, ...meta];
  const json = { schema: SCHEMA, kind: "summary", label: LABEL, meta };
  if (sa) {
    L.push("", `sets (urlbench sets): ${sa.sets.map((s) => `${s.id} ${s.urls} entries ${s.bytes} B${s.withBase ? ` (${s.withBase} with a base)` : ""}`).join("; ")}`);
    L.push("ds5 not run: research 38 section 10.2 reads it only if the node-test sparse list adds benchmark/url, and it does not");
    const times = saTimes(sa);
    json.sa_times = times;
    json.sa = {};
    for (const comparator of sa.sides.slice(1)) {
      const a = analyzeSa(sa, comparator);
      json.sa[comparator] = a;
      const head = comparator === BAR_COMPARATOR ? "S-A'" : comparator === sa.sides[1] ? "S-A" : "S-A also";
      L.push("", `${head}  ep9_url::parse time per URL / ${comparator} time per URL: ${sa.rounds} paired rounds (+${sa.warmup_rounds} warm-up), median [95% interval], IQR (${LABEL})`);
      if (comparator === sa.sides[1]) L.push(`  aim: geomean over the data sets at most ${AIM_LINE.toFixed(2)}, no set above ${SA_SET_LINE.toFixed(2)} (G)`);
      if (comparator === BAR_COMPARATOR) L.push(`  bar (route URL-PARSE-SPEED, the done line with the S-C ${BAR_SC_SET} word): every set median and the geomean median at most ${BAR_LINE.toFixed(2)}`);
      L.push(...SA_HARNESS);
      for (const s of a.sets) L.push(`  ${s.set}  ${ratioText(s)}  side of ${SA_SET_LINE.toFixed(2)}: ${s.side}`);
      L.push(`  geomean (per round, ${a.sets.length} sets)  ${ratioText(a.geomean)}  side of ${AIM_LINE.toFixed(2)}: ${a.geomean.side}; geomean of the set medians ${f4(a.geomean_of_medians)}`);
      L.push(`  word: ${a.word} (${LABEL})${comparator === BAR_COMPARATOR ? " (the S-A aim form, information)" : ""}`);
      if (comparator === BAR_COMPARATOR) {
        a.bar = { line: BAR_LINE, word: barWord(a) };
        L.push(`  bar word: ${a.bar.word} (${LABEL})`);
      }
    }
    L.push("", `S-A times: median ns per entry and ns per byte (${sa.rounds} rounds; cpu ${sa.cpu ?? "not pinned"}; ${sa.parses} parses per run)`);
    for (const set of sa.sets) L.push(`  ${set.id}  ${sa.sides.map((side) => `${side} ${f1(times[set.id][side].ns_per_url)} ns, ${f3(times[set.id][side].ns_per_byte)} ns/B`).join("; ")}`);
    const simd = [...new Set(sa.samples.map((s) => s.simd).filter(Boolean))];
    L.push(`  ep9_url SIMD: ${simd.join(" | ") || "no report line"}`);
    // The same all-sample comparison as the S-A word (saOutputs, outputsDiffer), over every side.
    const outs = saOutputs(sa);
    json.sa_check = {};
    L.push("", "CHECK: the entries that parse and the bytes of their hrefs (ok/hrefbytes), per set and side, over every measured sample; when not equal, each value with its rounds (the round field of sa.json)");
    for (const set of sa.sets) {
      const differ = outputsDiffer(outs, set.id, sa.sides);
      json.sa_check[set.id] = { equal: !differ, sides: outs[set.id] };
      const sideText = (side) => {
        const os = outs[set.id][side];
        if (os.length === 0) return `${side} no measured sample`;
        return `${side} ${differ ? os.map((o) => `${o.value} in ${roundsText(o.rounds)}`).join(", ") : os[0].value}`;
      };
      L.push(`  ${set.id}  ${sa.sides.map(sideText).join("; ")}${differ ? "  (NOT equal: a side parses other entries or gives other hrefs in a measured sample; read the per-side values)" : "  (equal)"}`);
    }
  }
  if (ir) {
    json.ir = ir.rows;
    L.push("", "S-A instructions: cachegrind --cache-sim=no (user mode), (Ir at 2a passes - Ir at a passes) / (a x entries)");
    for (const set of [...new Set(ir.rows.map((r) => r.set))]) {
      const rows = ir.rows.filter((r) => r.set === set);
      const ep9 = rows.find((r) => r.side === "ep9_url");
      const ratios = rows.filter((r) => r !== ep9).map((r) => `ep9_url/${r.side} ${f4(ep9.ir_per_entry / r.ir_per_entry)}`);
      L.push(`  ${set}  ${rows.map((r) => `${r.side} ${f1(r.ir_per_entry)} Ir, ${f3(r.ir_per_byte)} Ir/B`).join("; ")}; ${ratios.join(", ")}`);
    }
  }
  if (sblist) {
    json.sblist = { urls: sblist.urls, kept: sblist.kept, dropped: sblist.dropped };
    const d = sblist.dropped;
    L.push("", `S-B list: ${sblist.kept} of the ${sblist.urls} DS1 lines; dropped: ${d.fail_node} fail on node, ${d.fail_ep9rt_only} fail on ep9rt only, ${d.differ} parse to other hrefs (line numbers in sblist.json)`);
  }
  if (sb) {
    const a = analyzeCells(sb, { subject: "ep9rt", mode: "href" });
    json.sb = a;
    L.push("", `S-B  ep9rt / node, new URL(s).href over the S-B list: ${sb.rounds} paired rounds (+${sb.warmup_rounds} warm-up), ${sb.passes} timed passes per run (${LABEL})`);
    for (const r of a.ratios) {
      const aim = r.comparator === "node-jitless";
      L.push(`  ep9rt / ${r.comparator}  ${ratioText(r)}  side of ${AIM_LINE.toFixed(2)}: ${r.side}${aim ? `  aim: at most ${AIM_LINE.toFixed(2)} (G); word: ${aimWord(r)} (${LABEL})` : "  (also reported)"}`);
    }
    L.push(`  ns per URL: ${a.perCell.map((c) => `${c.engine} ${f1(c.ns_per_url.median)} ${iv(c.ns_per_url, f1)}`).join("; ")}`);
    for (const [k, why] of Object.entries(sb.refused)) L.push(`  REFUSED ${k}: ${why}`);
    for (const [k, why] of Object.entries(sb.failed)) L.push(`  FAILED ${k}: ${why}`);
  }
  if (bw) {
    const a = analyzeCells(bw, { stepEngine: "ep9rt" });
    json.bw = a;
    L.push("", `boundary workloads: end-to-end URL-class timings (ep9rt, the S-B list, ${bw.rounds} rounds; ns per URL, median [95% interval]; ${LABEL})`);
    L.push(`  ${a.perCell.map((c) => `${c.mode} ${f1(c.ns_per_url.median)} ${iv(c.ns_per_url, f1)}`).join("; ")}`);
    L.push("  the steps are API differences, not R38 10.3's component costs (R38 10.3's steps: the A-1 split block, an ep9rt with --features url-bench)");
    L.push(`  steps: ${a.steps.map((s) => `${s.to} - ${s.from} (${STEP_WHAT[`${s.from}>${s.to}`] ?? "an API difference"}) ${f1(s.median)} ${iv(s, f1)}`).join("; ")}`);
    for (const [k, why] of Object.entries(bw.refused)) L.push(`  REFUSED ${k}: ${why}`);
    for (const [k, why] of Object.entries(bw.failed)) L.push(`  FAILED ${k}: ${why}`);
  }
  if (split) {
    const a = analyzeSplit(split);
    json.split = a;
    L.push("", ...splitLines(split, a));
  }
  if (residual) {
    const a = analyzeResidual(residual);
    json.residual = a;
    L.push("", ...residualLines(residual, a));
  }
  if (classes) {
    const a = analyzeClasses(classes, { kinds: parseVariantKinds(variantKind) });
    json.classes = a;
    L.push("", ...classesLines(classes, a));
  }
  if (vm) {
    const a = analyzeVm(vm, { kinds: parseVariantKinds(variantKind) });
    json.vm = a;
    L.push("", ...vmLines(vm, a));
  }
  if (dhat) {
    json.dhat = dhat.rows;
    L.push("", "S-C  heap allocations per entry: DHAT, (blocks at 2a passes - blocks at a passes) / (a x entries)");
    L.push("  aim: 1 heap allocation per parse of an ASCII-host URL (the buffer), as ada (RA 10, M); the sets of ASCII-host URLs only: ds3, ds4");
    for (const set of [...new Set(dhat.rows.map((r) => r.set))]) {
      const rows = dhat.rows.filter((r) => r.set === set);
      L.push(`  ${set}  ${rows.map((r) => `${r.side} ${f3(r.blocks_per_entry)} blocks, ${f1(r.bytes_per_entry)} B`).join("; ")}`);
    }
    L.push("  note: each side's blocks include the result object of each entry (ada_parse of ada's C API: new ada::result; urlbench mirrors it with one Box): the parse's own count is blocks - 1; ada::parse of the C++ API, which node calls, has no such object; an entry with a base parses 2 URLs");
    const sc = scBarWord(dhat.rows);
    json.sc_bar = sc;
    if (sc) L.push(`  bar (route URL-PARSE-SPEED, the done line with the S-A' bar): ep9_url blocks per entry on ${sc.set} at most ${BAR_COMPARATOR}'s (${f3(sc.ep9_url)} vs ${f3(sc[BAR_COMPARATOR])}); word: ${sc.word} (${LABEL})`);
  }
  return { text: L.join("\n") + "\n", json };
}

// ---- command line ----

const LISTS = new Set(["ada", "engine", "engine-modes", "variant-kind"]);
const NUMS = new Set(["rounds", "warmup-rounds", "parses", "passes", "jobs", "cpu"]);
const camel = (k) => k.replace(/-([a-z])/g, (_, c) => c.toUpperCase());

export function parseArgs(argv) {
  const [cmd, ...rest] = argv;
  const o = { cmd, ada: [], engine: [], engineModes: [], variantKind: [], rounds: 31, warmupRounds: 1, parses: 2_000_000, passes: 3, jobs: 1 };
  if (cmd === "counts") o.parses = 100_000;
  for (let i = 0; i < rest.length; i++) {
    const a = rest[i];
    if (!a.startsWith("--") || i + 1 >= rest.length) throw new UsageError(`bad argument ${a}`);
    const k = a.slice(2);
    const v = rest[++i];
    if (LISTS.has(k)) o[camel(k)].push(v);
    else if (NUMS.has(k)) {
      if (!/^\d+$/.test(v)) throw new UsageError(`--${k} wants a whole number, got ${v}`);
      o[camel(k)] = Number(v);
    } else if (k === "modes") o.modes = v.split(",");
    else o[camel(k)] = v;
  }
  return o;
}

const need = (o, ...keys) => {
  for (const k of keys) if (o[k] === undefined || (Array.isArray(o[k]) && !o[k].length)) throw new UsageError(`${o.cmd} needs --${k.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`);
};

async function main(argv) {
  const o = parseArgs(argv);
  const readJson = (f) => (f ? JSON.parse(readFileSync(f, "utf8")) : undefined);
  let out;
  switch (o.cmd) {
    case "sa":
      need(o, "sets", "ep9", "ada", "out");
      if (o.rounds < 6) throw new UsageError("--rounds must be at least 6 (no 95% interval below)");
      out = cmdSa(o);
      break;
    case "counts":
      need(o, "tool", "valgrind", "sets", "ep9", "ada", "work", "out");
      out = await cmdCounts(o);
      break;
    case "sblist":
      need(o, "list", "script", "ep9rt", "node", "work", "outList", "out");
      out = cmdSblist(o);
      break;
    case "cells":
      need(o, "list", "script", "engine", "modes", "expectFrom", "work", "out");
      if (o.rounds < 6) throw new UsageError("--rounds must be at least 6 (no 95% interval below)");
      out = cmdCells(o);
      break;
    case "summary": {
      need(o, "txt", "json");
      const meta = o.meta ? readFileSync(o.meta, "utf8").trim().split("\n") : [];
      const s = summarize({ meta, sa: readJson(o.sa), ir: readJson(o.ir), dhat: readJson(o.dhat), sblist: readJson(o.sblist), sb: readJson(o.sb), bw: readJson(o.bw), split: readJson(o.split), residual: readJson(o.residual), classes: readJson(o.classes), vm: readJson(o.vm), variantKind: o.variantKind });
      writeFileSync(o.txt, s.text);
      writeFileSync(o.json, JSON.stringify(s.json, null, 1) + "\n");
      process.stdout.write(s.text);
      return 0;
    }
    default:
      throw new UsageError("usage: node speed.mjs sa | counts | sblist | cells | summary [flags] (header)");
  }
  writeFileSync(o.out, JSON.stringify(out, null, 1) + "\n");
  const bad = out.kind === "cells" && (Object.keys(out.refused).length || Object.keys(out.failed).length);
  return bad ? 1 : 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (e) => {
      process.stderr.write(`speed: ${e.message}\n`);
      process.exit(e instanceof UsageError ? 2 : 1);
    },
  );
}

