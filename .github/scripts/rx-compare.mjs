#!/usr/bin/env node
// The RX1 check of the test262 RegExp dirs (RX1 step 5 PR 3; the L4 corpus checks; ci.yml job
// rx1). It compares a test262 exec run of the RX0 build (`--features ep9_vm/rx0`, RX0 even with
// rx1 on) with a run of the RX1 build (`--features ep9_vm/rx1`) over the same files:
//
//   - a file that passes with RX0 and fails with RX1 fails the check (the RX1 gate: 0 such files);
//   - a file that passes only with RX1 is printed, not a failure;
//   - an infrastructure result (status "infra": a panic, a timeout, a worker crash) in either run
//     fails the check.
//
//   node .github/scripts/rx-compare.mjs RX0.json RX1.json [--md FILE]
//   node .github/scripts/rx-compare.mjs --run [--out-dir DIR] [--cargo CARGO] [--timeout-s N] [--md FILE]
//
//   --run        runs both builds first, RX0 then RX1, each as
//                `cargo run --release --locked -p ep9_test262 --features ep9_vm/rx0|ep9_vm/rx1 --
//                exec --json DIR/rx0.json|rx1.json <DIRS>`, then compares the two files. The runner
//                exits 1 when the failing set differs from the expectation file, which an RX1 run
//                may do: exit 0 and 1 are runs. Any other exit (2: an infrastructure error) stops
//                the check (exit 2). Each run has a wall-clock limit (--timeout-s, default 1500:
//                its build too); at the limit its process group is killed
//   --out-dir    where --run writes rx0.json and rx1.json (default target/rx-compare)
//   --cargo      the cargo to run (default cargo; the tests give a fake one)
//   --md         appends the counts and the file lists in Markdown (the CI step summary)
//
// Each file must be an exec summary (`"command":"exec"`) with `run_paths` (a run with path
// filters names every file it ran). The RX0 run's `features` must not have "rx1", the RX1 run's
// must; both must have run the same files, with at least one file under each dir of DIRS. A
// file passes when it is in `run_paths` and not in `results` (the summary lists every file that
// did not pass, each with the status "fail" or "infra"; any other status is refused).
//
// Exit status: 0 PASS; 1 FAIL (a file passes with RX0 and fails with RX1, or an infrastructure
// result); 2 usage, input or run error.
// Tests: node --test .github/scripts/rx-compare.test.mjs (fake runs and a fake cargo).

import { spawn } from "node:child_process";
import { appendFileSync, mkdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/** The test262 dirs of the plan (RX1 step 5, section 4.5 L4), as path prefixes of the runner. */
export const DIRS = [
  "test/built-ins/RegExp/",
  "test/built-ins/String/prototype/match/",
  "test/built-ins/String/prototype/matchAll/",
  "test/built-ins/String/prototype/replace/",
  "test/built-ins/String/prototype/replaceAll/",
  "test/built-ins/String/prototype/search/",
  "test/built-ins/String/prototype/split/",
  "test/language/literals/regexp/",
  "test/annexB/built-ins/RegExp/",
];

/** The default wall-clock limit of one --run run (its build too), in seconds. */
export const RUN_LIMIT_S = 1500;

/** The statuses of a result row: the runner lists only the files that did not pass. */
export const STATUSES = ["fail", "infra"];

export class InputError extends Error {}

/**
 * One exec summary (the parsed JSON of `ep9-test262 exec --json`) as { features, files, failing }:
 * files = the sorted run_paths, failing = path -> { status, cause, detail }. `what` names the
 * file in errors. An InputError when it is not an exec summary of a filtered run.
 */
export function readRun(json, what) {
  if (json === null || typeof json !== "object" || json.command !== "exec") {
    throw new InputError(`${what}: not an exec summary ("command":"exec")`);
  }
  if (!Array.isArray(json.features) || !Array.isArray(json.run_paths) || !Array.isArray(json.results)) {
    throw new InputError(`${what}: needs "features", "run_paths" and "results" (a run with path filters)`);
  }
  const files = [...new Set(json.run_paths)].sort();
  const failing = new Map();
  for (const r of json.results) {
    if (typeof r?.path !== "string" || typeof r.status !== "string") {
      throw new InputError(`${what}: a result without "path" or "status"`);
    }
    // A listed file counts as "did not pass", so a listed "pass" (or a new status) would hide
    // a file that passes with RX0 and fails with RX1: the check takes only these two.
    if (!STATUSES.includes(r.status)) {
      throw new InputError(`${what}: ${r.path} has the status "${r.status}" (a result is "fail" or "infra")`);
    }
    failing.set(r.path, { status: r.status, cause: r.cause ?? "", detail: r.detail ?? "" });
  }
  const ran = new Set(files);
  for (const p of failing.keys()) {
    if (!ran.has(p)) throw new InputError(`${what}: ${p} has a result but is not in run_paths`);
  }
  return { features: json.features, files, failing };
}

/**
 * The compare of two runs (readRun results). Returns { files, rx0Pass, rx1Pass, lost, gained,
 * infra }: lost = the files that pass with RX0 and fail with RX1 ({ path, cause, detail } of the
 * RX1 run), gained = the files that pass only with RX1 ({ path, cause, detail } of the RX0 run),
 * infra = the infrastructure results of either run ({ run, path, cause, detail }). An InputError
 * when the runs are not an RX0 run and an RX1 run of the same files.
 */
export function compare(rx0, rx1) {
  if (rx0.features.includes("rx1")) throw new InputError(`the RX0 run has the feature rx1 (features: ${rx0.features.join(",")})`);
  if (!rx1.features.includes("rx1")) throw new InputError(`the RX1 run lacks the feature rx1 (features: ${rx1.features.join(",") || "none"})`);
  const a = rx0.files.join("\n");
  const b = rx1.files.join("\n");
  if (a !== b) {
    const [s0, s1] = [new Set(rx0.files), new Set(rx1.files)];
    const only0 = rx0.files.filter((p) => !s1.has(p));
    const only1 = rx1.files.filter((p) => !s0.has(p));
    throw new InputError(
      `the runs ran other files (${rx0.files.length} and ${rx1.files.length}; only RX0: ${only0.slice(0, 3).join(" ") || "-"}; only RX1: ${only1.slice(0, 3).join(" ") || "-"})`,
    );
  }
  for (const d of DIRS) {
    if (!rx0.files.some((p) => p.startsWith(d))) throw new InputError(`no file of ${d} ran (a moved dir?)`);
  }
  const lost = [];
  const gained = [];
  const infra = [];
  let rx0Pass = 0;
  let rx1Pass = 0;
  for (const p of rx0.files) {
    const f0 = rx0.failing.get(p);
    const f1 = rx1.failing.get(p);
    if (f0?.status === "infra") infra.push({ run: "RX0", path: p, cause: f0.cause, detail: f0.detail });
    if (f1?.status === "infra") infra.push({ run: "RX1", path: p, cause: f1.cause, detail: f1.detail });
    if (!f0) rx0Pass += 1;
    if (!f1) rx1Pass += 1;
    if (!f0 && f1) lost.push({ path: p, cause: f1.cause, detail: f1.detail });
    if (f0 && !f1) gained.push({ path: p, cause: f0.cause, detail: f0.detail });
  }
  return { files: rx0.files.length, rx0Pass, rx1Pass, lost, gained, infra };
}

/** The report lines of a compare (no trailing newline). */
export function report(c) {
  const out = [
    `rx-compare: files ${c.files}, RX0 pass ${c.rx0Pass}, RX1 pass ${c.rx1Pass}, ` +
      `RX0-pass-RX1-fail ${c.lost.length}, RX1-only pass ${c.gained.length}, infrastructure results ${c.infra.length}`,
  ];
  for (const g of c.gained) out.push(`RX1 ONLY PASS ${g.path} (RX0: ${g.cause})`);
  for (const l of c.lost) out.push(`RX1 FAIL ${l.path} (RX0 pass): ${l.cause}: ${l.detail}`);
  for (const i of c.infra) out.push(`INFRA ${i.run} ${i.path}: ${i.cause}: ${i.detail}`);
  out.push(`rx-compare: ${ok(c) ? "PASS" : "FAIL"}`);
  return out.join("\n");
}

/** True when the compare passes: no file lost and no infrastructure result. */
export function ok(c) {
  return c.lost.length === 0 && c.infra.length === 0;
}

/** The Markdown form of a compare (the step summary). */
export function markdown(c) {
  const out = [
    "### RX1 vs RX0: the test262 RegExp dirs",
    "",
    "| Files | RX0 pass | RX1 pass | RX0 pass, RX1 fail | RX1-only pass | Infrastructure |",
    "|---|---|---|---|---|---|",
    `| ${c.files} | ${c.rx0Pass} | ${c.rx1Pass} | ${c.lost.length} | ${c.gained.length} | ${c.infra.length} |`,
    "",
  ];
  const list = (title, rows) => {
    if (rows.length === 0) return;
    out.push(`${title}:`, "");
    for (const r of rows) out.push(`- \`${r.path}\` (${r.cause})`);
    out.push("");
  };
  list("Pass with RX0, fail with RX1", c.lost);
  list("Pass only with RX1", c.gained);
  list("Infrastructure results", c.infra);
  out.push(`Result: **${ok(c) ? "PASS" : "FAIL"}**`, "");
  return out.join("\n");
}

export function parseArgs(argv) {
  const o = { run: false, outDir: "target/rx-compare", cargo: "cargo", timeoutS: RUN_LIMIT_S, md: null, files: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    const val = () => {
      if (i + 1 >= argv.length) throw new InputError(`${a} needs a value`);
      return argv[++i];
    };
    if (a === "--run") o.run = true;
    else if (a === "--out-dir") o.outDir = val();
    else if (a === "--cargo") o.cargo = val();
    else if (a === "--md") o.md = val();
    else if (a === "--timeout-s") {
      o.timeoutS = Number(val());
      if (!Number.isInteger(o.timeoutS) || o.timeoutS <= 0) throw new InputError("--timeout-s needs a whole number above 0");
    } else if (a.startsWith("--")) throw new InputError(`unknown flag ${a}`);
    else o.files.push(a);
  }
  if (o.run && o.files.length !== 0) throw new InputError("--run takes no JSON file arguments");
  if (!o.run && o.files.length !== 2) throw new InputError("give RX0.json and RX1.json, or --run");
  return o;
}

/** The cargo arguments of one --run run. */
export function runArgs(rx1, json) {
  return [
    "run",
    "--release",
    "--locked",
    "-p",
    "ep9_test262",
    "--features",
    rx1 ? "ep9_vm/rx1" : "ep9_vm/rx0",
    "--",
    "exec",
    "--json",
    json,
    ...DIRS,
  ];
}

/**
 * Runs `cmd args` with the output passed through; resolves to its exit status, or to null when
 * it ran past `limitS` seconds (its process group is killed) or did not start.
 */
function runLimited(cmd, args, limitS) {
  return new Promise((resolve) => {
    const child = spawn(cmd, args, { stdio: "inherit", detached: process.platform !== "win32" });
    let late = false;
    const timer = setTimeout(() => {
      late = true;
      console.error(`rx-compare: ${cmd} ${args.join(" ")} ran past ${limitS} s: killed`);
      try {
        if (process.platform === "win32") child.kill("SIGKILL");
        else process.kill(-child.pid, "SIGKILL");
      } catch {
        // the process ended already
      }
    }, limitS * 1000);
    child.on("error", (e) => {
      clearTimeout(timer);
      console.error(`rx-compare: cannot start ${cmd}: ${e.message}`);
      resolve(null);
    });
    child.on("exit", (code) => {
      clearTimeout(timer);
      resolve(late ? null : code);
    });
  });
}

function readJson(file) {
  let text;
  try {
    text = readFileSync(file, "utf8");
  } catch (e) {
    throw new InputError(`cannot read ${file}: ${e.message}`);
  }
  try {
    return JSON.parse(text);
  } catch (e) {
    throw new InputError(`${file}: not JSON: ${e.message}`);
  }
}

async function main() {
  let o;
  try {
    o = parseArgs(process.argv.slice(2));
  } catch (e) {
    console.error(`rx-compare: ${e.message}`);
    return 2;
  }
  let files = o.files;
  if (o.run) {
    mkdirSync(o.outDir, { recursive: true });
    files = [path.join(o.outDir, "rx0.json"), path.join(o.outDir, "rx1.json")];
    for (const [i, rx1] of [false, true].entries()) {
      const args = runArgs(rx1, files[i]);
      console.log(`rx-compare: ${o.cargo} ${args.join(" ")}`);
      const code = await runLimited(o.cargo, args, o.timeoutS);
      if (code !== 0 && code !== 1) {
        console.error(`rx-compare: the ${rx1 ? "RX1" : "RX0"} run exited ${code ?? "(killed or not started)"}: not a run (2 is an infrastructure error)`);
        return 2;
      }
    }
  }
  let c;
  try {
    c = compare(readRun(readJson(files[0]), files[0]), readRun(readJson(files[1]), files[1]));
  } catch (e) {
    if (!(e instanceof InputError)) throw e;
    console.error(`rx-compare: ${e.message}`);
    return 2;
  }
  console.log(report(c));
  if (o.md) appendFileSync(o.md, markdown(c));
  return ok(c) ? 0 : 1;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === path.resolve(process.argv[1])) {
  process.exitCode = await main();
}
