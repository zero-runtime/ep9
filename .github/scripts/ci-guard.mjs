#!/usr/bin/env node
// ci-guard.mjs: the rules that keep CI fast without a lost test (CI-TIME). File reads only: no
// cargo, no network, no YAML package (it reads the text of ci.yml as it is written today).
//
//   node .github/scripts/ci-guard.mjs [--root <repo>]   exit 0 if every rule holds, else 1
//   node --test .github/scripts/ci-guard.test.mjs       each rule against a broken ci.yml (lint job)
//
//   profile    .github/ci-debug-fast.toml sets `opt-level` only (so debug assertions and overflow
//              checks stay on), and each crate of crates/ is in it or in LEVEL0 below
//   packages   a package that `build + test` leaves out of its test command runs whole in the
//              builtins or the rt job, and no package runs whole in both
//   shards     the rows of test262-gc are shard 1..n with one n for each target, for both forms of
//              the dispatch input `only`
//   level0     the runs that must stay at opt-level 0 are there and do not use the profile
//   skips      a test that a command skips runs in the opt-level 0 steps of the builtins job
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const PROFILE = ".github/ci-debug-fast.toml";
export const CI = ".github/workflows/ci.yml";

/** The crates of crates/ that the profile must not name, each with the reason. */
export const LEVEL0 = {
  ep9_frontend: "its stack constants and depth tests are for the frames of level 0",
  ep9_cli: "its tests run the level 0 engine in the feature matrix; here it is a thin driver",
  ep9_hints: "a table crate; its tests are not slow at level 0",
  ep9_rx1: "no engine crate uses it yet; its tests take under 1 min",
  ep9_rt: "host code; the engine below it is in the profile",
  ep9_url: "no engine in its graph",
  ep9_http: "no engine in its graph",
  ep9_inspector: "its own workspace",
  ep9c: "its own workspace",
};
/** Packages of the profile that are not in crates/. */
const OTHER = ["regress"];
/** The jobs whose debug runs may use the profile. */
const FAST_JOBS = ["build-test", "builtins", "no-jit-units", "atomgate", "rt"];
/** Steps of those jobs that must run at level 0: [job, the start of the step name]. */
const LEVEL0_STEPS = [
  ["build-test", "spike-native tests (ep9_vm)"],
  ["builtins", "opt-level 0, ep9_vm and ep9_heap (the whole lib)"],
  ["builtins", "opt-level 0, ep9_vm and ep9_heap (the stack and scan tests)"],
  ["builtins", "T-A measure_forms (debug)"],
];
const TEST_STEP = "Run cargo test --workspace --locked";
const ONLY = "!(inputs.only == 'windows-x64,linux-x64')";

/** The jobs of a workflow text: name -> its lines, with no comment. */
export function jobsOf(ci) {
  const jobs = {};
  let job = null;
  let on = false;
  for (const raw of ci.split("\n")) {
    if (raw === "jobs:") on = true;
    if (!on || /^\s*#/.test(raw)) continue;
    const m = /^  ([\w-]+):$/.exec(raw);
    if (m) jobs[(job = m[1])] = [];
    else if (job) jobs[job].push(raw.replace(/\s# .*$/, ""));
  }
  return jobs;
}

/** The steps of a job: { name, cmds }, a command for each `&&`, `;` or line of its `run`. */
export function stepsOf(lines) {
  const steps = [];
  for (const line of lines) {
    if (/^      - /.test(line)) steps.push([]);
    if (steps.length) steps.at(-1).push(line);
  }
  return steps.map((body) => {
    const text = body.join("\n");
    const name = /\bname: (.*?)(?:, (?:run|if|env): .*)?$/m.exec(text)?.[1] ?? "";
    const i = text.search(/\brun: /);
    let run = i < 0 ? "" : text.slice(i + "run: ".length);
    // A folded scalar is 1 line; in a literal one each line is a command.
    if (run.startsWith(">-")) run = run.slice(2).replace(/\s*\n\s*/g, " ");
    const cmds = run
      .replace(/\\\n\s*/g, " ")
      .split(/&&|;|\n/)
      .map((c) => c.trim().replace(/ \}$/, ""))
      .filter(Boolean);
    return { name: name.replace(/^"|"$/g, ""), cmds };
  });
}

const isTest = (cmd) => /\bcargo\b.* test( |$)/.test(cmd);
const isFast = (cmd) => cmd.includes(PROFILE);
const packagesOf = (cmd) => [...cmd.matchAll(/(?: -p | --manifest-path crates\/)([\w-]+)/g)].map((m) => m[1]);
/** A test command with no target choice and no filter: every test of its packages. */
const isWhole = (cmd) => isTest(cmd) && !/ --(lib|test|doc|bins?|examples?)\b/.test(cmd) && !/ -- /.test(cmd);

function profile({ toml, crates }) {
  const faults = [];
  const named = [];
  for (const line of toml.split("\n").map((l) => l.trim())) {
    if (line === "" || line.startsWith("#")) continue;
    const table = /^\[profile\.dev\.package\.([\w-]+)\]$/.exec(line);
    if (table) named.push(table[1]);
    else if (!/^opt-level = [12]$/.test(line)) faults.push(`"${line}": only opt-level 1 or 2 may be set`);
  }
  for (const p of new Set(named)) {
    if (named.indexOf(p) !== named.lastIndexOf(p)) faults.push(`${p} is there 2 times`);
    if (LEVEL0[p]) faults.push(`${p} must stay at level 0: ${LEVEL0[p]}`);
    else if (!crates.includes(p) && !OTHER.includes(p)) faults.push(`${p} is no engine crate`);
  }
  for (const c of [...crates, ...OTHER]) {
    if (!LEVEL0[c] && !named.includes(c)) faults.push(`${c} is not there: add it, or put it in LEVEL0 with a reason`);
  }
  return faults;
}

function packages({ jobs }) {
  const step = jobs["build-test"]?.find((s) => s.name === TEST_STEP);
  const test = step?.cmds.find((c) => isTest(c) && c.includes(" --workspace"));
  if (!test) return [`build-test has no step "${TEST_STEP}" with a workspace test`];
  const faults = [];
  const out = [...test.matchAll(/ --exclude ([\w-]+)/g)].map((m) => m[1]);
  const whole = (job) => (jobs[job] ?? []).flatMap((s) => s.cmds).filter(isWhole).flatMap(packagesOf);
  for (const p of out) {
    if (!["builtins", "rt"].some((job) => whole(job).includes(p)))
      faults.push(`build + test leaves ${p} out, and no step of builtins or rt runs all its tests`);
  }
  const level0 = (s) => LEVEL0_STEPS.some(([job, name]) => job === "builtins" && s.name === name);
  for (const s of (jobs.builtins ?? []).filter((x) => !level0(x))) {
    for (const p of s.cmds.filter(isWhole).flatMap(packagesOf)) {
      if (!out.includes(p)) faults.push(`${p} runs in build + test and again in builtins ("${s.name}")`);
    }
  }
  return faults;
}

function shards({ ci }) {
  const job = jobsOf(ci)["test262-gc"] ?? [];
  const rows = { all: [], only: [] };
  for (const line of job) {
    const m = /^\s*(.*? && )?'(\{"target".*\})(?:, )?'/.exec(line);
    if (!m) continue;
    const here = JSON.parse(`[${m[2]}]`);
    rows.all.push(...here);
    if (!m[1]) rows.only.push(...here);
    else if (m[1] !== `${ONLY} && `) return [`an unknown condition: ${m[1]}`];
  }
  const faults = [];
  for (const [form, want] of [["all", 4], ["only", 2]]) {
    const targets = {};
    for (const r of rows[form]) (targets[r.target.name] ??= []).push(r);
    if (Object.keys(targets).length !== want) faults.push(`only=${form}: ${Object.keys(targets).length} targets, want ${want}`);
    for (const [name, t] of Object.entries(targets)) {
      const n = t[0].shards;
      const got = t.map((r) => r.shard).sort((a, b) => a - b).join(" ");
      const all = Array.from({ length: n }, (_, i) => i + 1).join(" ");
      if (t.some((r) => r.shards !== n) || got !== all) faults.push(`only=${form}: ${name} has the shards ${got} of ${t.map((r) => r.shards)}, want ${all}`);
    }
  }
  return faults;
}

function level0({ jobs }) {
  const faults = [];
  for (const [job, steps] of Object.entries(jobs)) {
    if (!FAST_JOBS.includes(job) && steps.some((s) => s.cmds.some(isFast))) faults.push(`the job ${job} uses ${PROFILE}`);
  }
  for (const [job, name] of LEVEL0_STEPS) {
    const step = jobs[job]?.find((s) => s.name === name);
    if (!step?.cmds.some(isTest)) faults.push(`the job ${job} has no test step "${name}"`);
    else if (step.cmds.some(isFast)) faults.push(`the step "${name}" uses ${PROFILE}`);
  }
  const [linux, other] = level0Vm(jobs);
  if (linux !== "") faults.push("the opt-level 0 step of the Linux targets does not run the whole ep9_vm lib");
  if (!other) faults.push("the opt-level 0 step of macos-arm64 and windows-x64 has no ep9_vm filters");
  return faults;
}

/** The filters of the ep9_vm command in the 2 opt-level 0 steps: "" for none, null: no command. */
function level0Vm(jobs) {
  return LEVEL0_STEPS.filter(([, name]) => name.startsWith("opt-level 0")).map(([job, name]) => {
    const cmd = jobs[job]?.find((s) => s.name === name)?.cmds.find((c) => isTest(c) && c.includes(" -p ep9_vm ") && / --lib\b/.test(c));
    return cmd === undefined ? null : (cmd.split(" -- ")[1] ?? "").trim();
  });
}

function skips({ jobs }) {
  const faults = [];
  const [linux, other] = level0Vm(jobs);
  const filters = (other ?? "").split(/\s+/).filter(Boolean);
  for (const [job, steps] of Object.entries(jobs)) {
    for (const [, test] of steps.flatMap((s) => s.cmds).flatMap((c) => [...c.matchAll(/ --skip[ =](\S+)/g)])) {
      if (linux !== "" || !filters.some((f) => test.includes(f)))
        faults.push(`the job ${job} skips ${test}, and the opt-level 0 steps do not run it on every target`);
    }
  }
  return faults;
}

const RULES = { profile, packages, shards, level0, skips };

/** Every fault of { ci, toml, crates }, as "<rule>: <what>". */
export function check(input) {
  const jobs = Object.fromEntries(Object.entries(jobsOf(input.ci)).map(([name, lines]) => [name, stepsOf(lines)]));
  return Object.entries(RULES).flatMap(([name, rule]) => rule({ ...input, jobs }).map((f) => `${name}: ${f}`));
}

export function load(root) {
  return {
    ci: readFileSync(path.join(root, CI), "utf8"),
    toml: readFileSync(path.join(root, PROFILE), "utf8"),
    crates: readdirSync(path.join(root, "crates"), { withFileTypes: true }).filter((d) => d.isDirectory()).map((d) => d.name),
  };
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const i = process.argv.indexOf("--root");
  const root = i > 0 ? process.argv[i + 1] : path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
  const faults = check(load(root));
  for (const f of faults) console.log(`ci-guard: FAIL ${f}`);
  if (faults.length === 0) console.log(`ci-guard: ok (${Object.keys(RULES).join(", ")})`);
  process.exit(faults.length === 0 ? 0 : 1);
}
