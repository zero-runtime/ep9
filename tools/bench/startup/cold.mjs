#!/usr/bin/env node
// The `-e 0` cold-start report of lane L5 (design section 9; RT-D11: a report, not a gate).
// Three subjects: A = `ep9 -e 0` (the engine floor), B = `ep9rt -e 0` (the runtime), N =
// `node -e 0` (node 24.22.1, the pin of ci.yml).
//
//   node tools/bench/startup/cold.mjs --ep9 target/release/ep9 --ep9rt target/release/ep9rt \
//     [--node node] [--bench target/release/ep9-bench] [--rounds 201] [--warmup 5] \
//     [--rss-runs 5] [--root .]
//
// Build A in the root workspace and B in crates/ep9_rt (its own workspace), both release:
//
//   cargo build --release --locked -p ep9_cli -p ep9_bench
//   cargo build --release --locked --manifest-path crates/ep9_rt/Cargo.toml --target-dir target
//
// 1. Equal builds: the LOCK and PROFILE checks of .github/scripts/rt-guards.mjs on --root. If
//    one fails, A and B are not equal builds (B - A would read the profile, not the runtime):
//    the report is VOID and prints no ratio.
// 2. Each subject must exit 0 with no stdout.
// 3. Wall time: --warmup runs of each, then --rounds paired rounds; the order alternates
//    (A B N, then N B A). The ratios B/N and A/N of each round; the median and its 95%
//    interval, with the IQR void rule of tools/bench/lib/stats.mjs (more than 5%: a host that
//    was not quiet). EP9_HASH_SEED=1 for every run.
// 4. Instructions (with --bench): ep9-bench --counter auto, 3 runs + 1 warm-up, for A and B;
//    the median. B - A in instructions.
// 5. Peak RSS and page reclaims: /usr/bin/time (-l on macOS, -f on Linux), the median of
//    --rss-runs runs; "-" where the host has no such tool.
//
// Output: TSV on stdout, one row per subject, then one row per ratio and the B - A row.
// Exit 0 when the report was made (VOID too), 1 when a subject failed, 2 on a usage error.
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { CHECKS, load } from "../../../.github/scripts/rt-guards.mjs";
import { median, verdict } from "../lib/stats.mjs";

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");

export const USAGE = `usage: cold.mjs --ep9 PATH --ep9rt PATH [--node PATH] [--bench PATH] [--rounds N]
                [--warmup N] [--rss-runs N] [--root DIR]`;

export function parseArgs(argv) {
  const o = { node: "node", rounds: 201, warmup: 5, rssRuns: 5, root: REPO, bench: null, ep9: null, ep9rt: null };
  const num = (k, v) => {
    const n = Number(v);
    if (!Number.isInteger(n) || n < 0) throw new Error(`${k} needs a whole number, got ${v}`);
    return n;
  };
  for (let i = 0; i < argv.length; i++) {
    const k = argv[i];
    const v = argv[i + 1];
    if (v === undefined) throw new Error(`${k} needs a value`);
    i++;
    if (k === "--ep9") o.ep9 = v;
    else if (k === "--ep9rt") o.ep9rt = v;
    else if (k === "--node") o.node = v;
    else if (k === "--bench") o.bench = v;
    else if (k === "--root") o.root = path.resolve(v);
    else if (k === "--rounds") o.rounds = num(k, v);
    else if (k === "--warmup") o.warmup = num(k, v);
    else if (k === "--rss-runs") o.rssRuns = num(k, v);
    else throw new Error(`unknown argument ${k}`);
  }
  if (!o.ep9 || !o.ep9rt) throw new Error("--ep9 and --ep9rt are needed");
  if (o.rounds < 1) throw new Error("--rounds must be 1 or more");
  return o;
}

/** The 3 subjects: { name, cmd, args }. */
export function subjects(o) {
  return [
    { name: "A", cmd: o.ep9, args: ["-e", "0"] },
    { name: "B", cmd: o.ep9rt, args: ["-e", "0"] },
    { name: "N", cmd: o.node, args: ["-e", "0"] },
  ];
}

/** The subject order of round `r`: A B N on even rounds, N B A on odd ones. */
export function orderOf(r, list) {
  return r % 2 === 0 ? [...list] : [...list].reverse();
}

const ENV = { ...process.env, EP9_HASH_SEED: "1" };

/** One run; its wall time in ns. Throws if the subject does not exit 0 with no stdout. */
export function runOnce(s, spawn = spawnSync) {
  const t0 = process.hrtime.bigint();
  const r = spawn(s.cmd, s.args, { env: ENV, encoding: "utf8" });
  const ns = Number(process.hrtime.bigint() - t0);
  if (r.error) throw new Error(`${s.name} (${s.cmd}): ${r.error.message}`);
  if (r.status !== 0 || r.stdout !== "") {
    throw new Error(`${s.name} (${s.cmd} ${s.args.join(" ")}): status ${r.status}, stdout ${JSON.stringify(r.stdout)}, stderr ${JSON.stringify(r.stderr)}`);
  }
  return ns;
}

/** Wall times of the paired rounds: { A: [ns...], B: [...], N: [...] }. */
export function wallRounds(list, rounds, warmup, run = runOnce) {
  for (let w = 0; w < warmup; w++) for (const s of list) run(s);
  const times = Object.fromEntries(list.map((s) => [s.name, []]));
  for (let r = 0; r < rounds; r++) {
    for (const s of orderOf(r, list)) times[s.name].push(run(s));
  }
  return times;
}

/** The ratios num/den of each round. */
export function pairRatios(times, num, den) {
  return times[num].map((t, i) => t / times[den][i]);
}

/** Peak RSS (bytes) and page reclaims from the stderr of /usr/bin/time; null when absent. */
export function parseTime(text, platform = process.platform) {
  if (platform === "darwin") {
    const rss = /(\d+)\s+maximum resident set size/.exec(text);
    const rec = /(\d+)\s+page reclaims/.exec(text);
    return rss && rec ? { rss: Number(rss[1]), reclaims: Number(rec[1]) } : null;
  }
  // GNU time with -f "ep9-cold-time %M %R": max RSS in KiB, minor page faults (reclaims).
  const m = /ep9-cold-time (\d+) (\d+)/.exec(text);
  return m ? { rss: Number(m[1]) * 1024, reclaims: Number(m[2]) } : null;
}

/** Median peak RSS and page reclaims over `runs` runs, or null (no /usr/bin/time here). */
export function memory(s, runs, platform = process.platform, spawn = spawnSync) {
  if (platform === "win32" || runs === 0 || !existsSync("/usr/bin/time")) return null;
  const flags = platform === "darwin" ? ["-l"] : ["-f", "ep9-cold-time %M %R"];
  const got = [];
  for (let i = 0; i < runs; i++) {
    const r = spawn("/usr/bin/time", [...flags, s.cmd, ...s.args], { env: ENV, encoding: "utf8" });
    const m = r.status === 0 ? parseTime(r.stderr ?? "", platform) : null;
    if (!m) return null;
    got.push(m);
  }
  return { rss: median(got.map((m) => m.rss)), reclaims: median(got.map((m) => m.reclaims)) };
}

/** The median instruction count of ep9-bench (3 runs, 1 warm-up), or null with the reason. */
export function instructions(bench, s, spawn = spawnSync) {
  if (!bench) return { median: null, note: "no --bench" };
  const dir = mkdtempSync(path.join(os.tmpdir(), "ep9-cold-"));
  try {
    const out = path.join(dir, `${s.name}.json`);
    const r = spawn(bench, ["--counter", "auto", "--runs", "3", "--warmup", "1", "--name", `cold-${s.name}`, "--out", out, "--", s.cmd, ...s.args], {
      env: ENV,
      encoding: "utf8",
    });
    let j = null;
    try {
      j = JSON.parse(readFileSync(out, "utf8"));
    } catch {}
    const m = j?.summary?.instructions?.median;
    if (r.status === 0 && typeof m === "number") return { median: m, note: j.counter ?? "" };
    return { median: null, note: `ep9-bench exit ${r.status}${j?.counter_note ? `: ${j.counter_note}` : ""}` };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/** The equal-build check: the LOCK and PROFILE checks of rt-guards.mjs. Errors, or []. */
export function equalBuilds(root) {
  const input = load(root);
  return ["LOCK", "PROFILE"].flatMap((name) => CHECKS[name](input).errs.map((e) => `${name}: ${e}`));
}

const ms = (ns) => (ns / 1e6).toFixed(3);
const fmt = (x) => (x === null || x === undefined ? "-" : String(x));

/** The TSV report. `voidWhy` (non-empty) makes it VOID: no ratio and no B - A row. */
export function report({ list, times, mem, ins, voidWhy }) {
  const rows = [["subject", "command", "wall_ms_median", "instructions", "peak_rss_bytes", "page_reclaims"].join("\t")];
  for (const s of list) {
    const m = mem[s.name];
    rows.push([s.name, [s.cmd, ...s.args].join(" "), ms(median(times[s.name])), fmt(ins[s.name]?.median), fmt(m?.rss), fmt(m?.reclaims)].join("\t"));
  }
  if (voidWhy.length > 0) {
    for (const w of voidWhy) rows.push(`VOID\t${w}`);
    return rows.join("\n") + "\n";
  }
  rows.push(["ratio", "pair", "median", "interval_lo", "interval_hi", "iqr_pct", "void"].join("\t"));
  for (const [num, den] of [["B", "N"], ["A", "N"]]) {
    const v = verdict(pairRatios(times, num, den), 1);
    rows.push(["ratio", `${num}/${den}`, v.median.toFixed(4), fmt(v.interval?.[0]?.toFixed(4)), fmt(v.interval?.[1]?.toFixed(4)), v.iqrPct.toFixed(2), v.void ? "VOID (IQR > 5%)" : "ok"].join("\t"));
  }
  const a = ins.A?.median;
  const b = ins.B?.median;
  rows.push(["B-A", "instructions", typeof a === "number" && typeof b === "number" ? String(b - a) : "-"].join("\t"));
  return rows.join("\n") + "\n";
}

/** The whole run; `deps` replaces the process spawns and the equal-build check in tests. */
export function cold(o, deps = {}) {
  const list = deps.subjects ?? subjects(o);
  const voidWhy = (deps.equalBuilds ?? equalBuilds)(o.root);
  const run = deps.run ?? runOnce;
  const times = wallRounds(list, o.rounds, o.warmup, run);
  const mem = {};
  const ins = {};
  for (const s of list) {
    mem[s.name] = (deps.memory ?? memory)(s, o.rssRuns);
    if (s.name !== "N") ins[s.name] = (deps.instructions ?? instructions)(o.bench, s);
  }
  return report({ list, times, mem, ins, voidWhy });
}

function main(argv) {
  let o;
  try {
    o = parseArgs(argv);
  } catch (e) {
    process.stderr.write(`cold.mjs: ${e.message}\n${USAGE}\n`);
    return 2;
  }
  const v = spawnSync(o.node, ["--version"], { encoding: "utf8" });
  process.stderr.write(`cold.mjs: node ${v.stdout?.trim() || "?"}; ${o.rounds} rounds, ${o.warmup} warm-up runs; EP9_HASH_SEED=1\n`);
  try {
    process.stdout.write(cold(o));
  } catch (e) {
    process.stderr.write(`cold.mjs: ${e.message}\n`);
    return 1;
  }
  return 0;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main(process.argv.slice(2));
}
