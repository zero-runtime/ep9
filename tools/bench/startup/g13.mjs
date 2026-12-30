#!/usr/bin/env node
// The start-up reads of M4 (a1-design.md section 7; the rows of expectations/startup-set.txt):
//
//   row                   base                      new                             line
//   ep9-e-0               node -e 0                 ep9 -e 0                        new / base <= 1.0   (exit 1)
//   typescript-js-1-call  ep9 ts1.js                ep9 --unit ts1.ep9u ts1.js      base / new >= 2.0   (exit 8a)
//   tsc/small-project     ep9 run --no-code-cache   ep9 run --code-cache=<dir>      base / new >= 1.5   (exit 2b)
//
//   rustc -O tools/bench/startup/starts.rs -o starts
//   bash scripts/sync-startup-set.sh
//   node tools/bench/startup/g13.mjs --ep9 target/release/ep9 --ep9c target/release/ep9c --starts ./starts \
//     --out g13.json [--rows id,id] [--rounds 31] [--cold 25] [--host tools/bench/hosts/<id>.toml] [--node node]
//   cargo xtask m4-exit --out m4-exit.md --g13 <target>=g13.json
//
// Wall time of whole processes (class W of 10-quality.md section 3): every case once per round, in
// turn, 20 rounds or more, EP9_HASH_SEED=1 for each run. starts.rs is the timer. The JSON holds the
// time of every round; the reader takes the best of each side, and shows the median of the ratios
// with its 95% interval. --cold n: n rounds of row ep9-e-0 with an empty file cache (this needs sudo
// with no question on Linux and macOS, an administrator on Windows).
//
// Before the timing of a row, its checks run. A row that fails one has no times, and `state` says why:
//   not built   a switch of `ep9` that the row needs does not exist yet
//   fails       a run ended with another status or wrote other bytes than node, or a unit was not used
//
// A number is a gate number only on a gate host in a quiet window: --host names the file of this
// machine, and the load is read before and after. Everything else is provisional, and the reader
// says so. Exit 0: the JSON is written (also with rows that are not built). 1: a run could not be
// made. 2: a usage error.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { ep9Version, forkState } from "../cross/kernels.mjs";
import { cpuModel, load1, loadCheck, readHostFile } from "../lib/host.mjs";
import { median, verdict } from "../lib/stats.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
export const FORM = 1;
export const TOOL = "tools/bench/startup/g13.mjs";
export const ROWS = ["ep9-e-0", "typescript-js-1-call", "tsc/small-project"];
/** What a read is made of: `input_paths` of tools/xtask/src/m4_exit.rs (a test there compares the lists). */
export const PATHS = [
  "crates",
  "Cargo.toml",
  "Cargo.lock",
  "rust-toolchain.toml",
  "third_party/regress.commit",
  "third_party/patches/regress",
  "third_party/icu4x.commit",
  "third_party/patches/icu4x",
  "third_party/oxc.commit",
  "third_party/patches/oxc",
  ".cargo",
  ".github/workflows/ci.yml",
  "scripts/m4-exit-log.sh",
  ".github/scripts/rt-guards.mjs",
  "tools/cdp",
  "tools/m4-tools",
  "tools/bench/startup/g13.mjs",
  "tools/bench/startup/starts.rs",
];
const TARGETS = { "linux-x64": "linux-x64", "linux-arm64": "linux-arm64", "darwin-arm64": "macos-arm64", "win32-x64": "windows-x64" };

export const USAGE = `usage: g13.mjs --ep9 PATH --starts PATH --out FILE [--ep9c PATH] [--inputs DIR] [--rows ID,ID]
               [--rounds N] [--cold N] [--host FILE] [--node PATH]`;

/** The one call behind typescript.js: 2 lines of TypeScript in, JavaScript out. */
export const TAIL = `
;(function () {
  var text = "const x: number = 1;\\nexport enum E { A = 1, B = A << 2 }\\n";
  var options = { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS };
  var out = ts.transpileModule(text, { compilerOptions: options }).outputText;
  (typeof print === "function" ? print : console.log)(out.length + "\\n" + out);
})();
`;

export class UsageError extends Error {}

export function parseArgs(argv) {
  const o = { ep9: null, ep9c: null, starts: null, out: null, node: process.execPath, inputs: path.join(ROOT, "third_party/startup-set"), rows: ROWS, rounds: 31, cold: 0, host: null };
  const keys = { "--ep9": "ep9", "--ep9c": "ep9c", "--starts": "starts", "--out": "out", "--node": "node", "--inputs": "inputs", "--host": "host" };
  for (let i = 0; i < argv.length; i += 2) {
    const [k, v] = [argv[i], argv[i + 1]];
    if (v === undefined) throw new UsageError(`${k} needs a value`);
    if (keys[k]) o[keys[k]] = v;
    else if (k === "--rows") o.rows = v.split(",");
    else if (k === "--rounds" || k === "--cold") {
      if (!/^\d+$/.test(v)) throw new UsageError(`${k} needs a whole number, not ${v}`);
      o[k.slice(2)] = Number(v);
    } else throw new UsageError(`unknown argument ${k}`);
  }
  for (const k of ["ep9", "starts", "out"]) if (!o[k]) throw new UsageError(`--${k} is needed`);
  for (const r of o.rows) if (!ROWS.includes(r)) throw new UsageError(`no row ${r} (${ROWS.join(", ")})`);
  if (o.rows.includes("typescript-js-1-call") && !o.ep9c) throw new UsageError("the row typescript-js-1-call needs --ep9c");
  if (o.rounds < 20) throw new UsageError("class W needs 20 rounds or more");
  return o;
}

/** The pins of a row: id -> its source text. */
export function pinnedRows(text) {
  const rows = {};
  for (const line of text.split("\n")) {
    const [id, status, source] = line.trim().split(/\s+/);
    if (id && !id.startsWith("#") && status === "pinned") rows[id] = source;
  }
  return rows;
}

/** `starts <cases> <rounds> [cold] raw`: name -> the milliseconds of each round. */
export function parseRaw(text, names, rounds) {
  const got = Object.fromEntries(text.split(/\r?\n/).filter(Boolean).map((l) => {
    const [name, ...ms] = l.split("\t");
    return [name, ms.map(Number)];
  }));
  for (const n of names) {
    if (got[n]?.length !== rounds || !got[n].every((x) => x > 0)) throw new Error(`the timer gave no ${rounds} times for ${n}`);
  }
  return got;
}

const ENV = { ...process.env, EP9_HASH_SEED: "1" };
delete ENV.NODE_OPTIONS;
delete ENV.NODE_COMPILE_CACHE;
const sha256 = (file) => createHash("sha256").update(readFileSync(file)).digest("hex");
const lf = (s) => s.replaceAll("\r\n", "\n");

function run(cmd, args, cwd) {
  const r = spawnSync(cmd, args, { env: ENV, cwd, encoding: "utf8", maxBuffer: 1 << 28 });
  if (r.error) throw new Error(`${cmd}: ${r.error.message}`);
  return { status: r.status ?? r.signal, stdout: lf(r.stdout), stderr: lf(r.stderr) };
}
const firstLine = (r) => (r.stderr.split("\n").find((l) => l.trim()) ?? r.stdout.split("\n")[0]).slice(0, 200);

/** Times `cases` ([name, command...]); null for a word that is not there. */
function time(o, dir, cases, rounds, cold = false) {
  const file = path.join(dir, "cases.txt");
  for (const word of cases.flat()) if (/[\t\n]/.test(word)) throw new Error(`a tab or a line end in ${word}`);
  writeFileSync(file, cases.map(([name, ...cmd]) => [name, "-", "run", ...cmd].join("\t") + "\n").join(""));
  const r = run(o.starts, [file, String(rounds), ...(cold ? ["cold"] : []), "raw"]);
  if (r.status !== 0) throw new Error(`the timer ended with ${r.status}: ${r.stderr.slice(0, 400)}`);
  return parseRaw(r.stdout, cases.map((c) => c[0]), rounds);
}

// ---- the rows: { state, why, checks, times, cold } ------------------------------------------------

export function rowStart(o, dir) {
  // A copy of node: this script runs in node, and a system keeps the file pages that a running
  // process maps. So with --cold the original would start from memory, and ep9 from the disk. (The
  // system libraries that both use stay in memory; node uses more of them, so this helps node.)
  const node = path.join(dir, path.basename(o.node));
  copyFileSync(o.node, node);
  for (const cmd of [o.ep9, node]) {
    const r = run(cmd, ["-e", "0"]);
    if (r.status !== 0 || r.stdout !== "") return { state: "fails", why: [`${path.basename(cmd)} -e 0: status ${r.status}, ${firstLine(r)}`] };
  }
  const cases = [["node", node, "-e", "0"], ["ep9", o.ep9, "-e", "0"]];
  return { state: "read", why: [], times: time(o, dir, cases, o.rounds), cold: o.cold ? time(o, dir, cases, o.cold, true) : null };
}

/** `load-stats: <key> <n>` of stderr, and its unit lines. */
export function loadStats(stderr) {
  const of = (k) => Number(new RegExp(`^load-stats: ${k} (\\d+)$`, "m").exec(stderr)?.[1] ?? NaN);
  return { compiles: of("compiles"), strings: of("string-compiles"), units: [...stderr.matchAll(/^load-stats: unit (.*)$/gm)].map((m) => m[1]) };
}

/** What is wrong with the runs from the source (a) and from the unit (b); node printed `want`. */
export function unitFaults(want, a, b, outcome) {
  const why = [];
  for (const [name, r] of [["source", a], ["unit", b]]) {
    if (r.status !== 0) why.push(`the ${name} run: status ${r.status}: ${firstLine(r)}`);
    else if (r.stdout !== want) why.push(`the ${name} run prints other text than node`);
  }
  if (!["load", "native-n/a"].includes(outcome)) why.push(`ep9c inspect says ${outcome}`);
  const [x, y] = [loadStats(a.stderr), loadStats(b.stderr)];
  if (x.compiles !== 1 || x.units.length) why.push(`the source run: ${x.compiles} compiles, ${x.units.length} units, not 1 and 0`);
  if (y.compiles !== 0 || y.units.length !== 1) why.push(`the unit run: ${y.compiles} compiles, ${y.units.length} units, not 0 and 1`);
  if (x.strings !== y.strings) why.push(`string compiles: ${x.strings} and ${y.strings}`);
  return why;
}

export function rowUnit(o, dir, source) {
  const file = path.join(o.inputs, "typescript-js-1-call/lib/typescript.js");
  if (!source.endsWith(`lib/typescript.js:sha256:${sha256(file)}`)) throw new Error(`${file} is not the file of the row (scripts/sync-startup-set.sh)`);
  const [js, unit, cache] = ["ts1.js", "ts1.ep9u", "node-cache"].map((f) => path.join(dir, f));
  writeFileSync(js, readFileSync(file, "utf8") + TAIL);
  const made = run(o.ep9c, ["build", "--bytecode", js, "-o", unit]);
  if (made.status !== 0) return { state: "fails", why: [`ep9c build: status ${made.status}: ${firstLine(made)}`] };
  const outcome = /^outcome: (.*)$/m.exec(run(o.ep9c, ["inspect", unit]).stdout)?.[1] ?? "nothing";
  const cached = path.join(dir, "cached.cjs");
  writeFileSync(cached, `require("node:module").enableCompileCache(process.argv[2]);\nrequire("./ts1.js");\n`);
  const b = ["--unit", unit, "--unit-strict", js];
  const plain = run(o.node, [js]);
  if (plain.status !== 0 || !plain.stdout) throw new Error(`node cannot run ts1.js: status ${plain.status}: ${firstLine(plain)}`);
  const why = unitFaults(plain.stdout, run(o.ep9, ["--load-stats", js]), run(o.ep9, ["--load-stats", ...b]), outcome);
  if (why.length) return { state: "fails", why };
  for (let i = 0; i < 2; i++) run(o.node, [cached, cache]);
  const cases = [["source", o.ep9, js], ["unit", o.ep9, ...b], ["node", o.node, js], ["node-cached", o.node, cached, cache]];
  return { state: "read", why: [], checks: { ts1_sha256: sha256(js), unit_bytes: readFileSync(unit).length, inspect: outcome }, times: time(o, dir, cases, o.rounds) };
}

export function rowTsc(o, dir, source) {
  const base = path.join(o.inputs, "tsc-small-project");
  const file = path.join(base, "project", path.basename(/hint-hono:([^:]+):/.exec(source)?.[1] ?? "none"));
  if (!source.endsWith(`:sha256:${sha256(file)}`)) throw new Error(`${file} is not the file of the row (scripts/sync-startup-set.sh)`);
  const tsc = path.join(base, "lib/tsc.js");
  const [cache, empty] = [path.join(dir, "code-cache"), path.join(dir, "empty.js")];
  const args = (out) => [tsc, "--outDir", path.join(dir, out), "--ignoreConfig", file];
  const off = ["run", "--no-code-cache"];
  const on = ["run", `--code-cache=${cache}`];
  mkdirSync(cache);
  writeFileSync(empty, "");
  const why = [];
  let state = "read";
  // Does tsc run, with the output of node?
  const want = run(o.node, args("node"));
  const got = run(o.ep9, ["run", ...args("ep9")]);
  const written = (d) => (existsSync(path.join(dir, d)) ? readdirSync(path.join(dir, d)).sort().map((f) => `${f} ${sha256(path.join(dir, d, f))}`).join("\n") : "");
  if (want.status !== 0 || !written("node")) throw new Error(`node cannot run the project: ${firstLine(want)}`);
  if (got.status !== 0 || written("ep9") !== written("node")) {
    state = "fails";
    why.push(`tsc in ep9: status ${got.status}, ${written("ep9") === written("node") ? "the files of node" : "other files than node"}: ${firstLine(got)}`);
  }
  // Is there a cache, and does it hold tsc after a run?
  for (const flags of [off, on]) {
    const r = run(o.ep9, [...flags, empty]);
    if (r.status !== 0) {
      state = "not built";
      why.push(`ep9 ${flags.join(" ").replace(cache, "<dir>")}: status ${r.status}: ${firstLine(r)}`);
    }
  }
  // The commands that are timed: with no cache, the run that fills the cache, and one from the cache.
  if (state === "read") {
    const text = run(o.node, [tsc, "-v"]).stdout;
    for (const [name, flags] of [["off", off], ["fill", on], ["on", on]]) {
      const r = run(o.ep9, [...flags, ...args(name)]);
      const v = run(o.ep9, [...flags, tsc, "-v"]);
      if (r.status === 0 && written(name) === written("node") && v.status === 0 && v.stdout === text) continue;
      state = "fails";
      why.push(`tsc in ep9 (cache: ${name}): status ${r.status}, ${written(name) === written("node") ? "the files of node" : "other files than node"}: ${firstLine(r)}; tsc -v: status ${v.status}`);
    }
    if (state === "read" && !readdirSync(cache).length) {
      state = "not built";
      why.push("the cache folder is empty after two runs of tsc");
    }
  }
  if (state !== "read") return { state, why };
  const main = [["cold", o.ep9, ...off, ...args("ep9")], ["warm", o.ep9, ...on, ...args("ep9")]];
  const version = [["cold-v", o.ep9, ...off, tsc, "-v"], ["warm-v", o.ep9, ...on, tsc, "-v"], ["node-v", o.node, tsc, "-v"]];
  return { state, why, times: { ...time(o, dir, main, o.rounds), ...time(o, dir, version, o.rounds) } };
}

// ---- the report ----------------------------------------------------------------------------------

const git = (args) => {
  const r = spawnSync("git", ["-C", ROOT, ...args], { encoding: "utf8" });
  return r.status === 0 ? r.stdout.trim() : null;
};

/** HEAD, whether a tracked file changed, and the ids of PATHS. */
export function treeOf() {
  const ids = PATHS.map((p) => [p, git(["rev-parse", "--verify", "--quiet", `HEAD:${p}`])]);
  return {
    commit: git(["rev-parse", "HEAD"]),
    dirty: git(["status", "--porcelain", "--untracked-files=no"]) !== "",
    tree: Object.fromEntries(ids.filter(([, id]) => id)),
  };
}

const RATIOS = { "ep9-e-0": ["ep9", "node"], "typescript-js-1-call": ["source", "unit"], "tsc/small-project": ["cold", "warm"] };

/** `a / b`: the best of each side, and the median of the rounds with its 95% interval. */
export function ratio(times, [a, b]) {
  const v = verdict(times[a].map((t, i) => t / times[b][i]), 1);
  const r = (x) => Number(x.toFixed(4));
  return { of: `${a} / ${b}`, best: r(Math.min(...times[a]) / Math.min(...times[b])), median: r(v.median), low: r(v.interval[0]), high: r(v.interval[1]), iqr_pct: r(v.iqrPct) };
}

function line(row) {
  if (row.state !== "read") return `${row.id}: ${row.state}: ${row.why.join("; ")}`;
  const show = (what, times, q) => `${row.id}${what}: ${Object.entries(times).map(([n, ms]) => `${n} ${Math.min(...ms).toFixed(2)} (median ${median(ms).toFixed(2)})`).join(", ")} ms; ${q.of} = ${q.best} best, ${q.median} median (${q.low} to ${q.high})`;
  return [show("", row.times, row.ratio), ...(row.cold ? [show(", empty file cache", row.cold, row.cold_ratio)] : [])].join("\n");
}

export function main(argv) {
  const o = parseArgs(argv);
  for (const k of ["ep9", "ep9c", "starts", "inputs"]) if (o[k]) o[k] = path.resolve(o[k]);
  const pins = pinnedRows(readFileSync(path.join(ROOT, "expectations/startup-set.txt"), "utf8"));
  const node = run(o.node, ["--version"]).stdout.trim();
  // (the program itself, not a script that starts it: each start of a wrapper would be in the time)
  o.node = run(o.node, ["-p", "process.execPath"]).stdout.trim();
  if (pins["ep9-e-0"] !== `node:${node.slice(1)}`) throw new Error(`node is ${node}; the row ep9-e-0 pins ${pins["ep9-e-0"]}`);
  const v = ep9Version(o.ep9);
  const host = o.host ? readHostFile(o.host) : null;
  if (host && host.cpu !== cpuModel()) throw new Error(`--host is for ${host.cpu}, this machine is ${cpuModel()}`);
  const load = () => (host ? loadCheck(load1(), host.idle_baseline_load1) : { load1: load1(), limit: null, pass: false, why: "no --host" });
  const report = {
    tool: TOOL,
    form: FORM,
    target: TARGETS[`${process.platform}-${process.arch}`] ?? `${process.platform}-${process.arch}`,
    ...treeOf(),
    forks: forkState(ROOT),
    engine: v.build?.commit ? `commit ${v.build.commit} ${v.build.dirty ? "dirty" : "clean"}` : null,
    build: v.engine_build,
    node,
    host: { id: host?.id ?? null, gate_host: host?.gate_host ?? false, cpu: cpuModel(), cpus: os.cpus().length, os: `${os.type()} ${os.release()}`, load_before: load(), load_after: null },
    rounds: o.rounds,
    rows: [],
  };
  for (const id of o.rows) {
    if (!pins[id]) throw new Error(`the row ${id} is not pinned`);
    const dir = realpathSync(mkdtempSync(path.join(os.tmpdir(), "ep9-g13-")));
    try {
      const r = { "ep9-e-0": rowStart, "typescript-js-1-call": rowUnit, "tsc/small-project": rowTsc }[id](o, dir, pins[id]);
      const row = { id, source: pins[id], ...r, ratio: r.times ? ratio(r.times, RATIOS[id]) : null };
      if (r.cold) row.cold_ratio = ratio(r.cold, RATIOS[id]);
      report.rows.push(row);
      console.log(line(row));
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }
  report.host.load_after = load();
  writeFileSync(o.out, JSON.stringify(report, null, 1) + "\n");
  console.log(`g13: wrote ${o.out}: ${report.target}, ${report.host.cpu}, node ${node}, ep9 ${report.engine ?? "with no build line"}${report.host.gate_host ? "" : "; provisional: no gate host"}`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (e) {
    console.error(`g13.mjs: ${e.message}${e instanceof UsageError ? `\n${USAGE}` : ""}`);
    process.exitCode = e instanceof UsageError ? 2 : 1;
  }
}
