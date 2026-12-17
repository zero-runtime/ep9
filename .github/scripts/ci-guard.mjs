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
//   jobs       each job of JOBS below has the head (name, `if`, targets, env; not the timeout) and
//              the test steps (the whole step: `if`, `env`, `run`) that stand there. These are the
//              steps that CI-TIME moved, split or put on the profile, and the runs that must stay at
//              opt-level 0. A change of one needs a second edit, in JOBS. Not checked: the steps
//              that are not in JOBS (atomgate too), and what a script or an xtask runs
//   level0     only FAST_JOBS use the profile, and only OPT_ENV_STEP sets an opt-level by env
//   skips      each `--skip` of a command is in SKIPPED with its open item
//   yaml       no "a::b" without quotes in a step that is written in { }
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
  ep9_rx1: "only the feature rx1 of ep9_vm uses it, and no default build has it; its tests take under 1 min",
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
/** The only step that may set CARGO_PROFILE_DEV_OPT_LEVEL. */
const OPT_ENV_STEP = "ep9_vm tests::calls (opt-level 2, debug assertions)";
/** The tests that a fast job skips -> the open item. Only tests of the ep9_vm lib, because the
 *  builtins job runs all of that lib at opt-level 0 (a step of JOBS). */
export const SKIPPED = {};
const TEST_STEP = "Run cargo test --workspace --locked";
const ONLY = "!(inputs.only == 'windows-x64,linux-x64')";

const CODE_RUN =
  "needs: scope if: ${{ !cancelled() && needs.scope.outputs.docs_only != 'true' && needs.scope.outputs.bench != 'true' && needs.scope.outputs.exit != 'true' }}";
const TARGETS =
  '${{ fromJSON(inputs.only == \'windows-x64,linux-x64\' && \'[{"name":"linux-x64","os":"ubuntu-24.04"}, {"name":"windows-x64","os":"windows-2025"}]\'' +
  ' || \'[{"name":"macos-arm64","os":"macos-15"}, {"name":"linux-x64","os":"ubuntu-24.04"}, {"name":"linux-arm64","os":"ubuntu-24.04-arm"}, {"name":"windows-x64","os":"windows-2025"}]\') }}';
const ON_4 = `${CODE_RUN} strategy: fail-fast: false matrix: include: ${TARGETS} runs-on: \${{ matrix.os }}`;
const ALWAYS = "if: ${{ !cancelled() }}";
const FAST = `cargo --config ${PROFILE}`;
const T_A = "probe::measure_forms -- --ignored --exact --nocapture probe::parse_stack_at_the_cap 2>&1 | tee t-a.log || rc=$?";

/** Job -> its head (the text above `steps:`) and its guarded steps, as `flat` writes them. */
export const JOBS = {
  "build-test": {
    head: `name: build + test (\${{ matrix.name }}) ${ON_4}`,
    steps: [
      `- { name: ${TEST_STEP}, run: '${FAST} test --workspace --exclude ep9_builtins --exclude xtask --exclude ep9_rt --exclude ep9_url --exclude ep9_http --features ep9_vm/fastdiff-hits --locked' }`,
      `- name: spike-native tests (ep9_vm) ${ALWAYS} run: cargo test -p ep9_vm --features spike-native --locked native`,
      `- name: zero text relocations (ep9_masm) ${ALWAYS} run: cargo test -p ep9_masm --no-default-features --features aot --locked`,
    ],
  },
  builtins: {
    head: `name: builtins (\${{ matrix.name }}) ${ON_4}`,
    steps: [
      `- name: ep9_builtins tests (debug) run: ${FAST} test -p ep9_builtins --features ep9_vm/jit --locked`,
      `- name: opt-level 0, the ep9_vm lib and ep9_heap ${ALWAYS} run: cargo test --locked -p ep9_vm --features jit,fastdiff-hits --lib && cargo test --locked -p ep9_heap`,
      `- name: xtask tests ${ALWAYS} run: cargo test --locked -p xtask`,
      `- name: T-A measure_forms (debug) ${ALWAYS} run: | rc=0 cargo test --locked -p ep9_frontend --lib ${T_A} grep '^T-[AD] ' t-a.log | tee -a "$GITHUB_STEP_SUMMARY" exit "$rc"`,
    ],
  },
  "feature-matrix": {
    head: `name: feature matrix (\${{ matrix.name }}) ${ON_4}`,
    steps: ["- run: cargo xtask feature-matrix"],
  },
  test262: {
    head: `name: test262 parse + exec (\${{ matrix.name }}) ${ON_4}`,
    steps: [
      `- { name: T-A measure_forms (release), if: "\${{ !cancelled() }}", run: 'rc=0; cargo test --locked -p ep9_frontend --release --lib ${T_A}; grep "^T-[AD] " t-a.log | tee -a "$GITHUB_STEP_SUMMARY"; exit "$rc"' }`,
    ],
  },
  "release-tests": {
    head: `name: release tests (\${{ matrix.name }}) ${ON_4}`,
    steps: [
      "- name: release tests (ep9_vm, ep9_builtins, ep9_frontend) run: cargo test --release --locked -p ep9_vm -p ep9_frontend --features ep9_vm/fastdiff-hits" +
        " && cargo test --release --locked -p ep9_builtins --lib --test all && cargo test --release --locked -p ep9_builtins --test all_serial -- --test-threads=1" +
        " && cargo test --release --locked -p ep9_builtins --doc",
    ],
  },
  "no-jit-units": {
    head: `name: no-jit units (linux-x64) ${CODE_RUN} runs-on: ubuntu-24.04`,
    steps: [
      `- name: no-jit unit tests (ep9_vm, ep9_builtins) env: EP9_EXPECT_NO_JIT: "1" run: ${FAST} test --locked -p ep9_vm -p ep9_builtins --no-default-features`,
    ],
  },
  miri: {
    head: `name: Miri (linux-x64) ${CODE_RUN} runs-on: ubuntu-24.04 env:`,
    steps: ["- name: Miri lane runner self-test (made-up lanes) run: bash scripts/miri.sh --self-test", "- name: Miri (5 lanes) run: bash scripts/miri.sh"],
  },
  rt: {
    head: `name: rt (\${{ matrix.target.name }}, \${{ matrix.leg }}) ${CODE_RUN} strategy: fail-fast: false matrix: target: ${TARGETS} leg: [debug, jitless, release] include: - leg: debug - leg: jitless - leg: release runs-on: \${{ matrix.target.os }}`,
    steps: [
      `- if: \${{ matrix.leg == 'debug' }} run: ${FAST} test --locked -p ep9_rt`,
      `- if: \${{ matrix.leg == 'debug' }} env: { EP9_RT_BIN: target/debug/ep9rt } run: ${FAST} test --locked -p ep9_cli --test run -- --include-ignored`,
      `- if: \${{ matrix.leg == 'jitless' }} run: ${FAST} test --locked -p ep9_rt --no-default-features`,
      `- if: \${{ matrix.leg == 'jitless' }} env: { EP9_RT_BIN: target/debug/ep9rt } run: ${FAST} test --locked -p ep9_cli --no-default-features --test run -- --include-ignored`,
    ],
  },
};

/** Lines as 1 text, each white space 1 space. */
const flat = (lines) => lines.join(" ").replace(/\s+/g, " ").trim();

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

/** The lines of each step of a job. */
function bodiesOf(lines) {
  const steps = [];
  for (const line of lines) {
    if (/^      - /.test(line)) steps.push([]);
    if (steps.length) steps.at(-1).push(line);
  }
  return steps;
}

/** The steps of a job: { name, text, cmds }, a command for each `&&`, `;` or line of its `run`. */
export function stepsOf(lines) {
  return bodiesOf(lines).map((body) => {
    const text = body.join("\n");
    const name = /\bname: (.*?)(?:, (?:run|if|env): .*)?$/m.exec(text)?.[1] ?? "";
    const i = text.search(/\brun: /);
    let run = i < 0 ? "" : text.slice(i + "run: ".length);
    // A folded scalar is 1 line; in a literal one each line is a command.
    if (run.startsWith(">-")) run = run.slice(2).replace(/\s*\n\s*/g, " ");
    const cmds = run
      .replace(/\\\n\s*/g, " ")
      .split(/&&|;|\n/)
      .map((c) => c.trim().replace(/ \}$/, "").replace(/^'|'$/g, ""))
      .filter(Boolean);
    return { name: name.replace(/^"|"$/g, ""), text: flat(body), cmds };
  });
}

const isTest = (cmd) => /\bcargo\b.* test( |$)/.test(cmd);
const isFast = (cmd) => cmd.includes(PROFILE);
const packagesOf = (cmd) => [...cmd.matchAll(/(?: -p | --manifest-path crates\/)([\w-]+)/g)].map((m) => m[1]);
/** A test command with no target choice and no filter: every test of its packages. */
const isWhole = (cmd) => isTest(cmd) && !/ --(lib|test|doc|bins?|examples?|no-run)\b/.test(cmd) && !/ -- /.test(cmd);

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
  for (const s of (jobs.builtins ?? []).filter((x) => !x.name.startsWith("opt-level 0"))) {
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

function jobs({ ci }) {
  const all = jobsOf(ci);
  const faults = [];
  for (const [job, want] of Object.entries(JOBS)) {
    const lines = all[job] ?? [];
    const top = lines.slice(0, lines.indexOf("    steps:"));
    // The timeouts, and the nightly of Miri, change for other reasons.
    const head = flat(top.filter((l) => !/^\s*(timeout(-minutes)?|MIRI_TOOLCHAIN): /.test(l)));
    if (head !== want.head) faults.push(`the head of the job ${job} is not the one of JOBS:\n  is   ${head}\n  want ${want.head}`);
    const steps = bodiesOf(lines).map(flat);
    for (const step of want.steps) {
      const n = steps.filter((s) => s === step).length;
      if (n !== 1) faults.push(`the job ${job} has this step of JOBS ${n} times, not once (if the change is right, change JOBS too):\n  ${step}`);
    }
  }
  return faults;
}

function level0({ ci, jobs }) {
  const faults = [];
  for (const [job, steps] of Object.entries(jobs)) {
    if (!FAST_JOBS.includes(job) && steps.some((s) => s.cmds.some(isFast))) faults.push(`the job ${job} uses ${PROFILE}`);
  }
  const sets = ci.split("\n").filter((l) => !/^\s*#/.test(l) && l.includes("CARGO_PROFILE_DEV_OPT_LEVEL")).length;
  const step = Object.values(jobs).flat().find((s) => s.name === OPT_ENV_STEP);
  if (sets !== 1 || !step?.text.includes("CARGO_PROFILE_DEV_OPT_LEVEL")) faults.push(`CARGO_PROFILE_DEV_OPT_LEVEL is set ${sets} times, want once, in the step "${OPT_ENV_STEP}"`);
  return faults;
}

function skips({ jobs }) {
  const faults = [];
  const used = new Set();
  for (const [job, steps] of Object.entries(jobs)) {
    for (const [, test] of steps.flatMap((s) => s.cmds).flatMap((c) => [...c.matchAll(/ --skip[ =](\S+)/g)])) {
      used.add(test);
      if (!SKIPPED[test]) faults.push(`the job ${job} skips ${test}, and SKIPPED has no open item for it`);
    }
  }
  for (const [test, item] of Object.entries(SKIPPED)) {
    if (!used.has(test)) faults.push(`no command skips ${test} now: take it out of SKIPPED (${item})`);
  }
  return faults;
}

/** An old YAML reader (PyYAML 3, libyaml and their ports) stops at "a::b" in { } when the value has
 *  no quotes. If GitHub reads the file with such a one, it refuses the file and no job runs. */
function yaml({ ci }) {
  const faults = [];
  for (const [i, line] of ci.split("\n").entries()) {
    if (!/^\s*- \{ /.test(line)) continue;
    const plain = line.replace(/ \} # .*$/, " }").replace(/'[^']*'|"[^"]*"/g, "");
    const at = /\S+:\S+/.exec(plain);
    if (at) faults.push(`line ${i + 1}: put the value with "${at[0]}" in quotes`);
  }
  return faults;
}

const RULES = { profile, packages, shards, jobs, level0, skips, yaml };

/** Every fault of { ci, toml, crates }, as "<rule>: <what>". */
export function check(input) {
  const steps = Object.fromEntries(Object.entries(jobsOf(input.ci)).map(([name, lines]) => [name, stepsOf(lines)]));
  return Object.entries(RULES).flatMap(([name, rule]) => rule({ ...input, jobs: steps }).map((f) => `${name}: ${f}`));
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
