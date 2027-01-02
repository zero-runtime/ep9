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
//              crate tests (id builtins) or the rt job, and no package runs whole in both; its build
//              step leaves out the same packages (else the test step builds the workspace again)
//   shards     the rows of test262-gc are shard 1..n, each once, with one n for each target, for both
//              forms of the dispatch input `only`. Here and in `matrix`: a target runs on its own
//              machine (OS)
//   matrix     the jobs that are split by parts (PARTS, CI-SPLIT): on each target, for both forms of
//              `only`, each part is in exactly 1 row, and each part has a step. In these jobs, in rx1
//              and in rt, each step with a `run` names its part, job or leg in its `if`, or it is a
//              set-up step (isSetup): else it runs again in each job of the target. The rows of the
//              feature matrix hold each set of tools/xtask/src/features.rs with and without its slow
//              test. The parts of fp-check are 1..n of the n in its command
//   count      the number of jobs in the header of ci.yml is right, a pull request has at most
//              MAX_JOBS jobs and MAX_MAC jobs on macOS (all lanes share the 500 and 50 of GitHub)
//   jobs       each job of JOBS below has the head (name, `if`, targets, env; not the timeout) and
//              the test steps (`steps`: the whole step, with `if`, `env`, `run`; `where`: only its
//              `if`) that stand there. These are the steps that CI-TIME and CI-SPLIT moved, split or
//              put on the profile, and the runs that must stay at opt-level 0. A change of one needs
//              a second edit, in JOBS. Not checked: the steps that are not in JOBS (atomgate too),
//              the command of a step in `where`, and what a script or an xtask runs
//   level0     only FAST_JOBS use the profile, and only OPT_ENV_STEP sets an opt-level by env
//   skips      each `--skip` of a command is in SKIPPED with its open item
//   yaml       no "a::b" without quotes in a step that is written in { }
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const PROFILE = ".github/ci-debug-fast.toml";
export const CI = ".github/workflows/ci.yml";
export const FEATURES = "tools/xtask/src/features.rs";
const MAX_JOBS = 220;
const MAX_MAC = 29;

/** The crates of crates/ that the profile must not name, each with the reason. */
export const LEVEL0 = {
  ep9_frontend: "its stack constants and depth tests are for the frames of level 0",
  ep9_cli: "its tests run the level 0 engine in the feature matrix; here it is a thin driver",
  ep9_hints: "a table crate; its tests are not slow at level 0",
  ep9_rx1: "its tests take under 1 min, and its debug stack probe checks opt-level 0 frames",
  ep9_rt: "host code; the engine below it is in the profile",
  ep9_url: "no engine in its graph",
  ep9_http: "no engine in its graph",
  ep9_os: "no engine in its graph",
  ep9_zlib: "no engine in its graph",
  ep9_crypto: "no engine in its graph",
  ep9_tls: "no engine in its graph",
  ep9_napi: "host code; the engine below it is in the profile",
  ep9_inspector: "its own workspace",
  ep9c: "its own workspace",
};
/** Packages of the profile that are not in crates/. */
const OTHER = ["regress"];
/** The jobs whose debug runs may use the profile. */
const FAST_JOBS = ["build-test", "builtins", "no-jit-units", "atomgate", "rt", "small-gates"];
/** The only step that may set CARGO_PROFILE_DEV_OPT_LEVEL. */
const OPT_ENV_STEP = "ep9_vm tests::calls (opt-level 2, debug assertions)";
/** The tests that a fast job skips -> the open item. Only tests of the ep9_vm lib, because the
 *  builtins job runs all of that lib at opt-level 0 (a step of JOBS). */
export const SKIPPED = {};
const TEST_STEP = "Run cargo test --workspace --locked";
const BUILD_STEP = "Run cargo build --workspace --all-targets --locked";

/** The machine of each target: a row with this name must have this `os`. */
const OS = { "macos-arm64": "macos-15", "linux-x64": "ubuntu-24.04", "linux-arm64": "ubuntu-24.04-arm", "windows-x64": "windows-2025" };
const ALL4 = Object.keys(OS);
const ONLY = ["linux-x64", "windows-x64"];
const ARM = ["macos-arm64", "linux-arm64"];
const cells = (names) => `[${names.map((name) => `{"name":"${name}","os":"${OS[name]}"}`).join(", ")}]`;
const CODE_RUN =
  "needs: scope if: ${{ !cancelled() && needs.scope.outputs.docs_only != 'true' && needs.scope.outputs.bench != 'true' && needs.scope.outputs.exit != 'true' }}";
const TARGETS = `\${{ fromJSON(inputs.only == 'windows-x64,linux-x64' && '${cells(ONLY)}' || '${cells(ALL4)}') }}`;
const ON_4 = `${CODE_RUN} strategy: fail-fast: false matrix: include: ${TARGETS} runs-on: \${{ matrix.os }}`;
/** A job with 1 row for each of its jobs. `flatHead` writes ROWS for the rows; rule `matrix` reads them. */
const ON_ROWS = `${CODE_RUN} strategy: fail-fast: false matrix: include: ROWS runs-on: \${{ matrix.os }}`;
const ALWAYS = "if: ${{ !cancelled() }}";
const FAST = `cargo --config ${PROFILE}`;
const T_A = "probe::measure_forms -- --ignored --exact --nocapture probe::parse_stack_at_the_cap 2>&1 | tee t-a.log || rc=$?";
/** The packages that `build + test` leaves out. */
const OUT = ["ep9_builtins", "xtask", "ep9_frontend", "ep9_intl", "ep9_temporal", "ep9_bigint", "ep9_rx1", "ep9_rt", "ep9_url", "ep9_http", "ep9_os", "ep9_napi", "ep9_zlib", "ep9_crypto", "ep9_tls"]
  .map((p) => `--exclude ${p}`)
  .join(" ");
/** A set-up step of a split job, which each of its rows runs: only these may have no part in `if`. */
const SETUP_CMD = /^(git config|rustup component add|rustup toolchain install|bash scripts\/sync-[\w-]+\.sh)( |$)/;
const SETUP_NAMES = ["Install zig 0.17.0", "Sync third_party/v8-mjsunit"];
const isSetup = (step) => SETUP_NAMES.includes(step.name) || step.cmds.every((c) => SETUP_CMD.test(c));
const PARTS_NAME = "${{ join(matrix.parts, ' + ') }}";
const inPart = (part) => `if: \${{ !cancelled() && contains(matrix.parts, '${part}') }}`;
const inJob = (job) => `if: \${{ !cancelled() && matrix.job == '${job}' }}`;

/** The jobs that are split by parts: job -> `key` (the field of a row: `parts` is a list of parts,
 *  `job` is 1 part) and, for each part, the targets that must have it in exactly 1 row. */
export const PARTS = {
  "small-gates": {
    key: "parts",
    on: { disasm: ALL4, kernels: ALL4, rolldown: ALL4, clippy: ["macos-arm64", "linux-arm64", "windows-x64"], simd: ["macos-arm64", "linux-x64"], opt2: ["linux-x64"] },
  },
  builtins: {
    key: "parts",
    on: { ep9_builtins: ALL4, "text and numbers": ALL4, "T-A": ALL4, "level 0": ALL4, xtask: ALL4, "front end lib": ALL4, "front end tests": ALL4 },
  },
  "release-tests": {
    key: "parts",
    on: { "ep9_vm and ep9_frontend": ALL4, ep9_builtins: ALL4, "ep9_vm with jit": ALL4, ep9_tier: ALL4, ep9_opt: ALL4 },
  },
  test262: { key: "job", on: { "test262 parse + exec": ALL4, "front end digests": ALL4 } },
  spikes: { key: "job", on: { "spike gates": ALL4, "Zen 3 report": ["linux-x64", "windows-x64"] } },
  "test262-t1": { key: "parts", on: { forced: ALL4, sampled: ALL4, opt: ALL4 } },
};
/** The run of a T1 step of `test262-t1`. */
const t1Run = (flag, json, tier = "baseline") =>
  `run: >- "target/release/ep9-test262\${{ runner.os == 'Windows' && '.exe' || '' }}" exec ${flag} ${tier} --timeout 60 --json ${json}`;

const upload = (cond, name, path, none = "warn") => `- uses: actions/upload-artifact if: \${{ ${cond} }} with: name: ${name} path: ${path} if-no-files-found: ${none}`;
/** Job -> its head (the text above `steps:`) and its guarded steps: `steps` as `flat` writes them
 *  (with no commit id of an action), `where` as condition -> the names of the steps that have it
 *  behind `!cancelled() && ` in their `if`. */
export const JOBS = {
  "build-test": {
    head: `name: build + test (\${{ matrix.name }}) ${ON_4}`,
    steps: [
      `- { name: ${TEST_STEP}, run: '${FAST} test --workspace ${OUT} --features ep9_vm/fastdiff-hits --locked' }`,
      `- name: spike-native tests (ep9_vm) ${ALWAYS} run: cargo test -p ep9_vm --features spike-native --locked native`,
      `- name: zero text relocations (ep9_masm) ${ALWAYS} run: cargo test -p ep9_masm --no-default-features --features aot --locked`,
    ],
  },
  builtins: {
    head: `name: crate tests (\${{ matrix.name }}, ${PARTS_NAME}) ${ON_ROWS}`,
    steps: [
      `- name: ep9_builtins tests (debug) ${inPart("ep9_builtins")} run: ${FAST} test -p ep9_builtins --features ep9_vm/jit,ep9_vm/rx2 --locked`,
      `- name: ep9_intl, ep9_temporal, ep9_bigint, ep9_rx1 tests (debug) ${inPart("text and numbers")} run: ${FAST} test -p ep9_intl -p ep9_temporal --features ep9_vm/jit,ep9_vm/fastdiff-hits --locked && ${FAST} test -p ep9_bigint -p ep9_rx1 --locked`,
      `- name: opt-level 0, the ep9_vm lib and ep9_heap ${inPart("level 0")} run: cargo test --locked -p ep9_vm --features jit,fastdiff-hits --lib && cargo test --locked -p ep9_heap`,
      `- name: xtask tests ${inPart("xtask")} run: cargo test --locked -p xtask`,
      `- name: T-A measure_forms (debug) ${inPart("T-A")} run: | rc=0 cargo test --locked -p ep9_frontend --lib ${T_A} grep '^T-[AD] ' t-a.log | tee -a "$GITHUB_STEP_SUMMARY" exit "$rc"`,
      `- name: ep9_frontend lib tests (debug) ${inPart("front end lib")} run: ${FAST} test --locked -p ep9_frontend --lib && ${FAST} test --locked -p ep9_frontend --doc`,
      `- name: ep9_frontend integration tests (debug) ${inPart("front end tests")} run: ${FAST} test --locked -p ep9_frontend --test '*' --bins --examples`,
    ],
  },
  "feature-matrix": {
    head: `name: feature matrix (\${{ matrix.name }}, \${{ matrix.part }}) ${ON_ROWS}`,
    steps: ["- run: cargo xtask feature-matrix ${{ matrix.args }}"],
  },
  test262: {
    head: `name: \${{ matrix.job }} (\${{ matrix.name }}) ${ON_ROWS}`,
    steps: [
      `- { name: T-A measure_forms (release), if: "\${{ !cancelled() && matrix.job == 'front end digests' }}", run: 'rc=0; cargo test --locked -p ep9_frontend --release --lib ${T_A}; grep "^T-[AD] " t-a.log | tee -a "$GITHUB_STEP_SUMMARY"; exit "$rc"' }`,
      upload("always()", "half-m0-exit-inputs-${{ matrix.name }}-${{ matrix.job == 'test262 parse + exec' && 'exec' || 'digests' }}", "| test262-parse.json test262-exec.json test262-exec-eager.json corpus-release.log corpus-debug.log nesting.log m4-exit.log") +
        " retention-days: 3",
    ],
    where: {
      "matrix.job == 'test262 parse + exec' && steps.sync.outcome == 'success'": [
        "test262 parse",
        "RX1 parse equality (ep9_rx1)",
        "test262 exec",
        "test262 exec, eager feedback",
        "test262 exec, GC-stress (S1, major GCs only) + eager feedback",
      ],
      "matrix.job == 'test262 parse + exec' && steps.sync.outcome == 'success' && matrix.name == 'linux-x64'": ["test262 exec, no-jit build (jitless, ics_only)"],
      "matrix.job == 'test262 parse + exec' && steps.sync.outcome == 'success' && steps.bench.outcome == 'success' && matrix.name != 'windows-x64'": ["bytecodegen corpus digest (debug)"],
      "matrix.job == 'front end digests' && steps.sync.outcome == 'success' && steps.bench.outcome == 'success'": ["bytecodegen corpus digest (release)"],
      "matrix.job == 'front end digests'": ["nesting caps (m0-exit item 7 log)", "M4 exit log"],
    },
  },
  "test262-t1": {
    head: `name: test262 in T1 (\${{ matrix.name }}, ${PARTS_NAME}) ${ON_ROWS}`,
    steps: [
      "- name: Build the test262 runner (tier-stress) if: ${{ !cancelled() && (contains(matrix.parts, 'forced') || contains(matrix.parts, 'sampled') || contains(matrix.parts, 'opt')) }}" +
        " run: cargo build --release --locked -p ep9_test262 --features ep9_vm/tier-stress",
      `- name: test262 exec, forced T1 ${inPart("forced")} ${t1Run("--force-tier", "test262-exec-t1.json")}`,
      `- name: test262 exec, sampled T1 ${inPart("sampled")} ${t1Run("--tier", "test262-exec-t1s.json")}`,
      `- name: test262 exec, forced T2 ${inPart("opt")} ${t1Run("--force-tier", "test262-exec-t2.json", "opt")}`,
    ],
  },
  "exit-input-files": {
    head: `name: exit input files ${CODE_RUN.replace("needs: scope", "needs: [scope, test262]")} runs-on: ubuntu-24.04`,
    steps: [
      "- uses: actions/download-artifact with: pattern: half-m0-exit-inputs-* path: halves",
      `- name: join the halves run: | set -euo pipefail shopt -s nullglob for t in ${ALL4.join(" ")}; do mkdir -p "joined/$t"` +
        ` for half in "halves/half-m0-exit-inputs-$t-"*; do cp -n "$half"/* "joined/$t/"; done (cd "joined/$t" && echo "$t:" *) done`,
      ...ALL4.map((t) => upload("!cancelled()", `m0-exit-inputs-${t}`, `joined/${t}/`, ARM.includes(t) ? "${{ inputs.only == 'windows-x64,linux-x64' && 'ignore' || 'warn' }}" : "warn")),
    ],
  },
  "test262-gc": {
    head: `name: test262 GC-stress (\${{ matrix.name }}, \${{ matrix.shard }}\${{ matrix.shard2 && format('+{0}', matrix.shard2) }}/\${{ matrix.shards }}) ${ON_ROWS}`,
    steps: [
      "- name: \"test262 exec, GC-stress (${{ inputs.gc_mode == 's0' && 'S0' || 'S1' }}) + eager feedback\" env: SHARDS: ${{ matrix.shard }} ${{ matrix.shard2 }} OF: ${{ matrix.shards }}" +
        " EXE: ${{ runner.os == 'Windows' && '.exe' || '' }} EP9_GC_GENERATIONAL: ${{ inputs.gc_mode == 's0' && '0' || '1' }}" +
        ' run: | cargo build --release --locked -p ep9_test262 rc=0 for shard in $SHARDS; do out="$(cargo xtask m0-exit --gc-shard "$shard/$OF")" set -f prefixes=($out) set +f' +
        ' if [ "${#prefixes[@]}" -eq 0 ]; then echo "::error::cargo xtask m0-exit --gc-shard $shard/$OF printed no prefix" exit 1 fi echo "shard $shard/$OF: ${#prefixes[@]} path prefixes" mkdir -p "gc-$shard"' +
        ' "target/release/ep9-test262$EXE" exec --gc-stress 1 --feedback-threshold 0 \\ --timeout 60 --skip-list expectations/test262-gc-skip.txt --json "gc-$shard/test262-exec-gc.json" \\ "${prefixes[@]}" || rc=$? done exit "$rc"',
      ...["shard", "shard2"].map((k) =>
        upload(k === "shard" ? "always()" : "always() && matrix.shard2", `m0-exit-inputs-gc-\${{ matrix.name }}-\${{ matrix.${k} }}-of-\${{ matrix.shards }}`, `gc-\${{ matrix.${k} }}/test262-exec-gc.json`)),
    ],
  },
  spikes: {
    head: `name: \${{ matrix.job }} (\${{ matrix.name }}) ${ON_ROWS}`,
    steps: [],
    where: {
      "matrix.job == 'spike gates'": ["SP-Dispatch gate", "SP-GC gate", "SP-JIT-mem gate", "Spike B structural gate", "Spike B placement (b) gate", "Spike B unit gate"],
      "matrix.job == 'spike gates' && matrix.name == 'windows-x64'": ["Spike B Win64 unwind (windows-x64)", "SP-Unit Win64 unwind (windows-x64)"],
      "matrix.job == 'spike gates' && (matrix.name == 'macos-arm64' || matrix.name == 'linux-arm64')": ["v8-v7 checkout (Spike C)", "Spike C gate"],
      "matrix.job == 'Zen 3 report'": ["SP-Dispatch Zen 3 branchy report (x64)"],
    },
  },
  "fp-check": {
    head: `name: fp-check (linux-x64, \${{ matrix.part }}/3) ${CODE_RUN} strategy: fail-fast: false matrix: part: [1, 2, 3] runs-on: ubuntu-24.04`,
    steps: ["- name: fp-check run: cargo xtask fp-check --part ${{ matrix.part }}/3"],
  },
  "small-gates": {
    head: `name: \${{ matrix.job }} (\${{ matrix.name }}) ${ON_ROWS}`,
    steps: [
      `- ${inPart("clippy")} run: cargo clippy --workspace --all-targets --locked -- -D warnings`,
      `- name: ep9_vm tests::calls (opt-level 2, debug assertions) ${inPart("opt2").replace(" }}", " && matrix.name == 'linux-x64' }}")} env: CARGO_PROFILE_DEV_OPT_LEVEL: "2" CARGO_PROFILE_DEV_DEBUG_ASSERTIONS: "true" CARGO_TARGET_DIR: \${{ runner.temp }}/opt2 run: cargo test -p ep9_vm --locked --lib tests::calls`,
    ],
    where: {
      "contains(matrix.parts, 'disasm')": ["ep9_vm handlers", "ep9_vm handler frames", "ep9_heap barrier"],
      "contains(matrix.parts, 'kernels')": ["kernels"],
      "contains(matrix.parts, 'simd')": ["SIMD tests (each body forced; debug)"],
      "contains(matrix.parts, 'rolldown')": ["rolldown-plugin-ep9 tests (T1, the debug ep9c, T2, the debug ep9, T3)"],
    },
  },
  "release-tests": {
    head: `name: release tests (\${{ matrix.name }}, ${PARTS_NAME}) ${ON_ROWS}`,
    steps: [
      `- name: release tests (ep9_vm, ep9_frontend) ${inPart("ep9_vm and ep9_frontend")} run: cargo test --release --locked -p ep9_vm -p ep9_frontend --features ep9_vm/fastdiff-hits`,
      `- name: release tests (ep9_builtins) ${inPart("ep9_builtins")} run: cargo test --release --locked -p ep9_builtins --lib --test all && cargo test --release --locked -p ep9_builtins --test all_serial -- --test-threads=1` +
        " && cargo test --release --locked -p ep9_builtins --doc",
      `- name: release tests with jit (ep9_vm lib) ${inPart("ep9_vm with jit")} run: cargo test --release --locked -p ep9_vm --features ep9_vm/jit,ep9_vm/rx2 --lib`,
      `- name: release tests with jit (ep9_tier) ${inPart("ep9_tier")} run: cargo test --release --locked -p ep9_tier -p ep9_rx2`,
      `- name: release tests (ep9_opt) ${inPart("ep9_opt")} run: cargo test --release --locked -p ep9_opt`,
    ],
  },
  "no-jit-units": {
    head: `name: no-jit units (linux-x64) ${CODE_RUN} runs-on: ubuntu-24.04`,
    steps: [
      `- name: no-jit unit tests (ep9_vm, ep9_builtins) env: EP9_EXPECT_NO_JIT: "1" run: ${FAST} test --locked -p ep9_vm -p ep9_builtins --no-default-features`,
    ],
  },
  // The only job whose ep9 has a startup snapshot inside. Without the last command it passes with none.
  snapshot: {
    head: `name: startup snapshot (linux-x64) ${CODE_RUN} runs-on: ubuntu-24.04`,
    steps: [
      "- run: cargo xtask snapshot --profile dev-opt --locked",
      "- name: ep9_cli tests with the snapshot inside env: EP9_SNAPSHOT_FILE: ${{ github.workspace }}/target/dev-opt/startup.snapshot EP9_SNAPSHOT: check" +
        " run: cargo test --profile dev-opt --locked -p ep9_cli && target/dev-opt/ep9 snapshot check",
    ],
  },
  // STD-RUST section 8: ep9_rt embedded TypeScript lib files must pass ep9-typecheck with 0 errors and 0 any.
  "lib-types": {
    head: `name: lib-types (linux-x64) ${CODE_RUN} runs-on: ubuntu-24.04`,
    steps: [
      "- name: Check ep9_rt TypeScript lib files (cargo xtask lib-types) run: cargo xtask lib-types",
    ],
  },
  miri: {
    head: `name: Miri (linux-x64, \${{ matrix.lanes }}) ${CODE_RUN} strategy: fail-fast: false matrix: lanes: [ep9_url, all but ep9_url] runs-on: ubuntu-24.04 env:`,
    steps: [
      "- name: Miri lane runner self-test (made-up lanes) run: bash scripts/miri.sh --self-test",
      "- name: Miri (the lanes) run: bash scripts/miri.sh ${{ matrix.lanes == 'ep9_url' && '--only' || '--skip' }} url",
    ],
  },
  rx1: {
    head: `name: rx1 (linux-x64, \${{ matrix.part }}) ${CODE_RUN} strategy: fail-fast: false matrix: part: [debug, release] runs-on: ubuntu-24.04`,
    steps: [
      "- name: ep9_vm RegExp tests with rx1 (debug) if: ${{ !cancelled() && matrix.part == 'debug' }} run: cargo test --locked -p ep9_vm --features rx1 --lib regexp",
      "- name: ep9_vm RegExp tests with rx1 (release) if: ${{ !cancelled() && matrix.part == 'release' }} run: cargo test --locked --release -p ep9_vm --features rx1 --lib regexp",
      "- name: ep9_builtins RegExp and String tests with rx1 (debug) if: ${{ !cancelled() && matrix.part == 'debug' }} run: cargo test --locked -p ep9_builtins --features ep9_vm/rx1 --test regexp --test regexp_glue --test string",
    ],
    where: {
      "matrix.part == 'debug'": [
        "clippy with rx1 (ep9_vm, ep9_builtins)",
        "clippy with rx1 and rx0 (ep9_vm, ep9_builtins)",
        "rustdoc with rx1 (ep9_vm)",
        "rx-compare tests",
        "mjsunit RegExp files with RX1 (debug)",
        "mjsunit RegExp files with RX0 (debug)",
      ],
      "matrix.part == 'release'": [
        "RX0 against RX1 on the test262 and mjsunit regexps (release)",
        "ep9_rx1 interpreter against its runner on the test262 regexps (release)",
        "Build the test262 runner, RX0 and RX1 (release)",
        "test262 RegExp dirs, RX0 against RX1 (rx-compare)",
      ],
    },
  },
  // The steps of rt with this name have macOS and Windows.
  "aot-gate": {
    head:
      `name: AOT gate (\${{ matrix.name }}) ${CODE_RUN} strategy: fail-fast: false matrix: include:` +
      ` \${{ fromJSON(inputs.only == 'windows-x64,linux-x64' && '${cells(["linux-x64"])}' || '${cells(["linux-x64", "linux-arm64"])}') }} runs-on: \${{ matrix.os }}`,
    steps: [
      "- name: The release ep9 run: cargo build --release --locked -p ep9_cli",
      "- name: Ahead-of-time code in ep9 against node env: PROGRAMS: ${{ github.event_name == 'pull_request' && 'short' || 'all' }}" +
        " COUNT: ${{ github.event_name == 'pull_request' && '40' || '400' }} STRICT: ${{ github.event_name == 'push' && '--strict' || '' }} run: bash tools/aot-gate/ci.sh",
    ],
  },
  rt: {
    head:
      `name: rt (\${{ matrix.target.name }}, \${{ matrix.leg }}) ${CODE_RUN} strategy: fail-fast: false matrix: target: ${TARGETS} leg: [debug, jitless, release]` +
      " include: - leg: debug - leg: jitless - leg: release - leg: release run target: { name: windows-x64, os: windows-2025 } runs-on: ${{ matrix.target.os }}",
    steps: [
      `- if: \${{ matrix.leg == 'debug' }} run: ${FAST} test --locked -p ep9_rt`,
      `- if: \${{ matrix.leg == 'debug' }} env: { EP9_RT_BIN: target/debug/ep9rt } run: ${FAST} test --locked -p ep9_cli --test run -- --include-ignored`,
      `- if: \${{ matrix.leg == 'jitless' }} run: ${FAST} test --locked -p ep9_rt --no-default-features`,
      `- if: \${{ matrix.leg == 'jitless' }} env: { EP9_RT_BIN: target/debug/ep9rt } run: ${FAST} test --locked -p ep9_cli --no-default-features --test run -- --include-ignored`,
      "- if: ${{ matrix.leg == 'release' }} run: cargo test --locked -p ep9_rt --release ${{ matrix.target.name == 'macos-arm64' && '-j 1' || '-j 2' }}",
      "- if: ${{ matrix.leg == 'release run' || (matrix.leg == 'release' && matrix.target.name != 'windows-x64') }} env: { EP9_RT_BIN: target/release/ep9rt }" +
        " run: cargo build --locked -p ep9_rt --release --bins && cargo test --locked -p ep9_cli --release ${{ matrix.target.name == 'macos-arm64' && '-j 1' || '-j 2' }} --test run --test debugger --test cdp --test a1 -- --include-ignored",
    ],
    where: {
      "matrix.leg == 'debug'": [
        "cold.mjs and g13.mjs tests (fake engines)",
        "ep9_inspector (fmt, clippy, rustdoc, tests in debug and release)",
        "Fetch the Unicode 17.0.0 files of ep9_url",
        "ep9_url (fmt, clippy, rustdoc, tests in debug and release)",
        "ep9_http (fmt, clippy, rustdoc, tests in debug and release)",
        "ep9_os (fmt, clippy, rustdoc, tests in debug and release)",
        "ep9_napi (fmt, clippy, rustdoc, tests in debug and release)",
        "ep9_zlib (fmt, clippy, rustdoc, tests in debug and release)",
        "Sync third_party/wycheproof",
        "ep9_crypto (fmt, clippy, rustdoc, tests in debug and release, the vectors of Wycheproof)",
        "ep9_tls (fmt, clippy, rustdoc, tests in debug and release)",
      ],
      "matrix.leg == 'debug' && matrix.target.name == 'linux-x64'": ["ep9_url wasm32 builds and twin tests (simd128 off and on)"],
      "matrix.target.name == 'linux-x64' && matrix.leg == 'debug'": ["rt-guards.mjs and hono-vendor.mjs (self-test, then the checks)", "gc-lint of crates/ep9_rt/src"],
      "matrix.leg == 'release'": ["ep9_rt URLPattern data (the 369 cases, release)"],
      "((matrix.leg == 'release' && matrix.target.name == 'macos-arm64') || matrix.leg == 'release run')": ["Ahead-of-time code in ep9 against node"],
    },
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

/** The steps of a job: { name, text, cmds, cond }: a command for each `&&`, `;` or line of its `run`, and its `if`. */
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
    const cond = /^ {6}(?:- | {2})if: (.*)$/m.exec(text)?.[1] ?? /^ {6}- \{ .*?\bif: "([^"]*)"/.exec(text)?.[1] ?? "";
    return { name: name.replace(/^"|"$/g, ""), text: flat(body), cmds, cond };
  });
}

/** The rows of a split job: the targets that the dispatch input `only` leaves out, then the others. */
const ROWS = /include: \$\{\{ fromJSON\(format\('\[\{0\}\{1\}\]', inputs\.only != 'windows-x64,linux-x64' && '([^']*)' \|\| '', '([^']*)'\)\) \}\}/;

/** The rows of a job as GitHub makes them, 1 for each job of the run: for a push or a pull request
 *  (`form` "all"), or for a dispatch with the input `only` (`form` "only"). Null: a form of matrix
 *  that this file does not know. */
export function rowsOf(lines, form) {
  const text = flat(lines);
  const top = text.slice(0, text.indexOf(" steps: "));
  if (!/(^| )matrix: /.test(top)) return [{}];
  const all = form === "all";
  try {
    const rows = ROWS.exec(top);
    if (rows) return JSON.parse(`[${all ? rows[1] : ""}${rows[2]}]`);
    const four = /(include|target): \$\{\{ fromJSON\(inputs\.only == 'windows-x64,linux-x64' && '([^']*)' \|\| '([^']*)'\) \}\}/.exec(top);
    const targets = four && JSON.parse(all ? four[3] : four[2]);
    if (four?.[1] === "include") return targets;
    // The mode jobs (bench-set, exit-inputs): the last form of the expression is the 1 "off" leg.
    const off = /include: \$\{\{ fromJSON\( ?\(?(?:github\.event_name|inputs\.exit_inputs) .* \|\| '(\[\{"name":"off"[^']*\])'\) \}\}/.exec(top);
    if (off) return JSON.parse(off[1]);
    if (!four && top.includes("fromJSON(")) return null;
    const list = / (leg|part|lanes): \[([^\]]*)\]/.exec(top);
    if (!list) return null;
    const cross = list[2].split(", ").flatMap((v) => (targets ?? [undefined]).map((target) => ({ [list[1]]: v, ...(target && { target }) })));
    // A row of `include` with a target of its own is 1 more job.
    const more = [...top.matchAll(/- leg: ([\w ]+?) (?:timeout: \d+ )?target: \{ name: ([\w-]+), os: ([\w.-]+) \}/g)].map((m) => ({ leg: m[1], target: { name: m[2], os: m[3] } }));
    return [...cross, ...more];
  } catch {
    return null;
  }
}

const isTest = (cmd) => /\bcargo\b.* test( |$)/.test(cmd);
const isFast = (cmd) => cmd.includes(PROFILE);
const packagesOf = (cmd) => [...cmd.matchAll(/(?: -p | --manifest-path crates\/)([\w-]+)/g)].map((m) => m[1]);
/** A test command with no target choice and no filter: every test of its packages. */
const isWhole = (cmd) => isTest(cmd) && !/ --(lib|test|doc|bins?|examples?|no-run)\b/.test(cmd) && !/ -- /.test(cmd);
/** The target choices that are every test of a package together, each in a command with no filter. */
const KINDS = ["--lib", "--test '*'", "--bins", "--examples", "--doc"];
/** The packages whose tests all run in `cmds`: in 1 whole command, or in 1 or more by target kind. */
function wholePackages(cmds) {
  const kinds = {};
  for (const cmd of cmds.filter((c) => isTest(c) && !/ -- | --no-run\b/.test(c))) {
    for (const p of packagesOf(cmd)) for (const k of KINDS) if (`${cmd} `.includes(` ${k} `)) (kinds[p] ??= new Set()).add(k);
  }
  return [...cmds.filter(isWhole).flatMap(packagesOf), ...Object.keys(kinds).filter((p) => kinds[p].size === KINDS.length)];
}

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
  const whole = (job) => wholePackages((jobs[job] ?? []).flatMap((s) => s.cmds));
  const build = jobs["build-test"].find((s) => s.name === BUILD_STEP)?.cmds.find((c) => c.includes(" --workspace")) ?? "";
  const built = [...build.matchAll(/ --exclude ([\w-]+)/g)].map((m) => m[1]);
  if (built.join(" ") !== out.join(" ")) faults.push(`the build step of build + test leaves out "${built.join(" ")}" and the test step "${out.join(" ")}": the test step would build the workspace again`);
  for (const p of out) {
    if (!["builtins", "rt"].some((job) => whole(job).includes(p)))
      faults.push(`build + test leaves ${p} out, and no step of builtins or rt runs all its tests`);
  }
  const again = (jobs.builtins ?? []).filter((s) => !s.name.startsWith("opt-level 0")).flatMap((s) => s.cmds);
  for (const p of new Set(wholePackages(again))) {
    if (!out.includes(p)) faults.push(`${p} runs in build + test and again in builtins`);
  }
  return faults;
}

const FORMS = [["all", 4], ["only", 2]];

/** [job, form, target, its rows] for each target of a job, or a fault. */
function byTarget(ci, job, faults) {
  const out = [];
  for (const [form, want] of FORMS) {
    const rows = rowsOf(jobsOf(ci)[job] ?? [], form);
    const targets = {};
    for (const r of rows ?? []) (targets[r.name] ??= []).push(r);
    const n = Object.keys(targets).length;
    if (n !== want) faults.push(`${job}, only=${form}: ${rows ? `${n} targets, want ${want}` : "the matrix has a form that ci-guard.mjs does not know"}`);
    for (const [name, t] of Object.entries(targets)) {
      const other = t.find((r) => r.os !== OS[name]);
      if (other) faults.push(`${job}, only=${form}: ${name} runs on ${other.os}, want ${OS[name]}`);
      out.push([form, name, t]);
    }
  }
  return out;
}

function shards({ ci }) {
  const faults = [];
  for (const [form, name, t] of byTarget(ci, "test262-gc", faults)) {
    const n = t[0].shards;
    const got = t.flatMap((r) => ("shard2" in r ? [r.shard, r.shard2] : [r.shard])).sort((a, b) => a - b).join(" ");
    const all = Array.from({ length: n }, (_, i) => i + 1).join(" ");
    if (t.some((r) => r.shards !== n) || got !== all) faults.push(`only=${form}: ${name} has the shards ${got} of ${[...new Set(t.map((r) => r.shards))]}, want ${all}`);
  }
  return faults;
}

/** The sets of tools/xtask/src/features.rs, and those with the slow test. */
function setsOf(features) {
  const body = (from) => features.slice(features.indexOf(from), features.indexOf("];", features.indexOf(from)));
  const sets = [...body("const SETS:").matchAll(/\(\s*"([\w-]+)",/g)].map((m) => m[1]);
  const slow = [...body("const SLOW_SETS:").matchAll(/"([\w-]+)"/g)].map((m) => m[1]);
  return { sets, slow };
}

function matrix({ ci, features, jobs: steps }) {
  const faults = [];
  const all = jobsOf(ci);
  for (const [job, { key, on }] of Object.entries(PARTS)) {
    for (const [form, name, t] of byTarget(ci, job, faults)) {
      const got = t.flatMap((r) => r[key] ?? []);
      for (const p of new Set([...got, ...Object.keys(on).filter((q) => on[q].includes(name))])) {
        const n = got.filter((q) => q === p).length;
        const want = on[p]?.includes(name) ? 1 : 0;
        if (n !== want) faults.push(`${job}, only=${form}: ${name} has the part "${p}" ${n} times, want ${want}`);
      }
    }
  }
  // The steps and the parts name each other, so no part is a row with nothing to run, and no step
  // runs in no row or in each row.
  const values = (job, key) => [...new Set((rowsOf(all[job] ?? [], "all") ?? []).map((r) => r[key]))];
  const split = { ...Object.fromEntries(Object.entries(PARTS).map(([job, { on }]) => [job, Object.keys(on)])), rx1: values("rx1", "part"), rt: values("rt", "leg") };
  const asked = (text) => [...text.matchAll(/contains\(matrix\.parts, '([^']+)'\)|matrix\.(?:job|part|leg) == '([^']+)'/g)].map((m) => m[1] ?? m[2]);
  for (const [job, parts] of Object.entries(split)) {
    const runs = (steps[job] ?? []).filter((s) => s.cmds.length > 0);
    const named = new Set(runs.flatMap((s) => asked(s.cond)));
    for (const p of new Set(asked(flat(all[job] ?? [])))) if (!parts.includes(p)) faults.push(`${job}: a step asks for the part "${p}", which no row has`);
    for (const p of parts) if (!named.has(p)) faults.push(`${job}: no step has the part "${p}"`);
    for (const s of runs) if (asked(s.cond).length === 0 && !isSetup(s)) faults.push(`${job}: the step "${s.name || s.cmds[0]}" names no part in its \`if\`, so each job of a target runs it`);
  }
  const { sets, slow } = setsOf(features);
  if (sets.length < 4 || slow.length < 2) faults.push(`${FEATURES}: SETS or SLOW_SETS is not as this file reads it`);
  for (const [form, name, t] of byTarget(ci, "feature-matrix", faults)) {
    const got = [];
    for (const r of t) {
      const m = /^((?:--set [\w-]+ )*)--slow (skip|only)$/.exec(r.args);
      if (!m) { faults.push(`feature-matrix, only=${form}: ${name} has the arguments "${r.args}"`); continue; }
      const own = [...m[1].matchAll(/--set ([\w-]+)/g)].map((x) => x[1]);
      got.push(...(own.length ? own : sets).map((x) => `${x} ${m[2]}`));
    }
    const want = [...sets.map((x) => `${x} skip`), ...slow.map((x) => `${x} only`)];
    if (got.toSorted().join(", ") !== want.toSorted().join(", ")) faults.push(`feature-matrix, only=${form}: ${name} runs ${got.toSorted().join(", ")}; want ${want.toSorted().join(", ")}`);
  }
  // fp-check: the parts 1..n of the n in its command.
  const n = /--part \$\{\{ matrix\.part \}\}\/(\d+)/.exec(flat(all["fp-check"] ?? []))?.[1];
  const fp = (rowsOf(all["fp-check"] ?? [], "all") ?? []).map((r) => r.part).join(" ");
  if (fp !== Array.from({ length: Number(n) || 0 }, (_, i) => i + 1).join(" ") || !n) faults.push(`fp-check has the parts ${fp} of ${n}`);
  return faults;
}

/** Each job of a push or a pull request: the number of all, and of those on macOS. */
export function countJobs(ci) {
  const faults = [];
  let jobs = 0;
  let mac = 0;
  for (const [job, lines] of Object.entries(jobsOf(ci))) {
    const rows = rowsOf(lines, "all");
    if (!rows) faults.push(`${job}: the matrix has a form that ci-guard.mjs does not know`);
    jobs += rows?.length ?? 0;
    mac += (rows ?? []).filter((r) => (r.os ?? r.target?.os ?? "").startsWith("macos")).length;
  }
  return { jobs, mac, faults };
}

function count({ ci }) {
  const { jobs, mac, faults } = countJobs(ci);
  const said = [...ci.slice(0, ci.indexOf("\nname: CI\n")).matchAll(/(\d+) jobs \((\d+) on macOS\)/g)];
  if (said.length !== 1 || Number(said[0][1]) !== jobs || Number(said[0][2]) !== mac) faults.push(`the header must say "${jobs} jobs (${mac} on macOS)" once; it says ${said.map((m) => m[0]).join(", ") || "nothing"}`);
  if (jobs > MAX_JOBS) faults.push(`${jobs} jobs, at most ${MAX_JOBS}`);
  if (mac > MAX_MAC) faults.push(`${mac} jobs on macOS, at most ${MAX_MAC}`);
  return faults;
}

function jobs({ ci, jobs: input }) {
  const all = jobsOf(ci);
  const faults = [];
  for (const [job, want] of Object.entries(JOBS)) {
    const lines = all[job] ?? [];
    const top = lines.slice(0, lines.indexOf("    steps:"));
    // The timeouts, and the nightly of Miri, change for other reasons.
    const head = flat(top.filter((l) => !/^\s*(timeout(-minutes)?|MIRI_TOOLCHAIN): /.test(l))).replace(ROWS, "include: ROWS");
    if (head !== want.head) faults.push(`the head of the job ${job} is not the one of JOBS:\n  is   ${head}\n  want ${want.head}`);
    // The commit id of an action changes for other reasons too.
    const steps = bodiesOf(lines).map((body) => flat(body).replace(/(uses: [\w/-]+)@[0-9a-f]{40}/, "$1"));
    for (const step of want.steps) {
      const n = steps.filter((s) => s === step).length;
      if (n !== 1) faults.push(`the job ${job} has this step of JOBS ${n} times, not once (if the change is right, change JOBS too):\n  ${step}`);
    }
    for (const [cond, names] of Object.entries(want.where ?? {})) {
      for (const name of names) {
        const got = input[job].filter((s) => s.name === name).map((s) => s.cond);
        if (got.length !== 1 || got[0] !== `\${{ !cancelled() && ${cond} }}`) faults.push(`the job ${job} must have the step "${name}" once with this condition, \`where\` of JOBS:\n  is   ${got.join(", ") || "not there"}\n  want ${cond}`);
      }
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

const RULES = { profile, packages, shards, matrix, count, jobs, level0, skips, yaml };

/** Every fault of { ci, toml, crates, features }, as "<rule>: <what>". */
export function check(input) {
  const steps = Object.fromEntries(Object.entries(jobsOf(input.ci)).map(([name, lines]) => [name, stepsOf(lines)]));
  return Object.entries(RULES).flatMap(([name, rule]) => rule({ ...input, jobs: steps }).map((f) => `${name}: ${f}`));
}

export function load(root) {
  return {
    ci: readFileSync(path.join(root, CI), "utf8"),
    toml: readFileSync(path.join(root, PROFILE), "utf8"),
    features: readFileSync(path.join(root, FEATURES), "utf8"),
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
