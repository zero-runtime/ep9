// node --test .github/scripts/ci-guard.test.mjs
// Each rule of ci-guard.mjs: the real tree is green, and the same files with 1 fault are red.
import assert from "node:assert/strict";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { check, countJobs, jobsOf, load, PARTS, rowsOf, SKIPPED } from "./ci-guard.mjs";

const REAL = load(path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../.."));

/** The real input with `from` (there exactly `n` times) changed to `to` in `file` ("ci", "toml" or "features"). */
function broken(file, from, to, n = 1) {
  assert.equal(REAL[file].split(from).length, n + 1, `the fixture text is there ${n} times: ${from}`);
  return { ...REAL, [file]: REAL[file].replaceAll(from, () => to) };
}

/** `input` has exactly 1 fault that starts with `want`. The rule `jobs` also sees each change of a
 *  step of JOBS, and the rule `count` each row that is there or not; the tests of the other rules
 *  leave those faults out. */
function red(input, want) {
  const faults = check(input).filter((f) => ["jobs: ", "count: "].every((rule) => want.startsWith(rule) || !f.startsWith(rule)));
  assert.equal(faults.length, 1, faults.join("\n"));
  assert.ok(faults[0].startsWith(want), faults[0]);
}

test("the real tree is green", () => {
  assert.deepEqual(check(REAL), []);
});

test("profile: only opt-level, every engine crate, no level 0 crate", () => {
  const vm = "[profile.dev.package.ep9_vm]\nopt-level = 2\n";
  red(broken("toml", vm, `${vm}debug-assertions = false\n`), "profile: \"debug-assertions = false\"");
  red(broken("toml", vm, `[profile.dev]\n${vm}`), 'profile: "[profile.dev]"');
  red(broken("toml", vm, vm.replace("2", "3")), 'profile: "opt-level = 3"');
  red(broken("toml", "[profile.dev.package.ep9_heap]\nopt-level = 1\n", ""), "profile: ep9_heap is not there");
  red(broken("toml", vm, `${vm}[profile.dev.package.ep9_frontend]\nopt-level = 1\n`), "profile: ep9_frontend must stay at level 0");
  red(broken("toml", vm, `${vm}[profile.dev.package.oxc_parser]\nopt-level = 1\n`), "profile: oxc_parser is no engine crate");
  red(broken("toml", vm, vm + vm), "profile: ep9_vm is there 2 times");
  red({ ...REAL, crates: [...REAL.crates, "ep9_new"] }, "profile: ep9_new is not there");
});

test("packages: a package is in build + test or in another job, not in none and not in both", () => {
  // The build step and the test step of build + test leave out the same packages.
  const out = "--exclude ep9_builtins --exclude xtask ";
  red(broken("ci", out, `${out}--exclude ep9_bytecode `, 2), "packages: build + test leaves ep9_bytecode out");
  red(broken("ci", out, "--exclude ep9_builtins ", 2), "packages: xtask runs in build + test and again in builtins");
  red(broken("ci", " --exclude ep9_frontend", "", 2), "packages: ep9_frontend runs in build + test and again in builtins");
  red(broken("ci", `build --workspace --all-targets ${out}`, "build --workspace --all-targets --exclude ep9_builtins "), "packages: the build step of build + test leaves out");
  red(broken("ci", "run: cargo test --locked -p xtask\n", "run: cargo test --locked -p xtask --lib\n"), "packages: build + test leaves xtask out");
  red(broken("ci", "run: cargo test --locked -p xtask\n", "run: cargo test --locked -p xtask -- gc_lint\n"), "packages: build + test leaves xtask out");
  red(broken("ci", "run: cargo test --locked -p xtask\n", "run: cargo test --locked -p xtask --no-run\n"), "packages: build + test leaves xtask out");
  red(broken("ci", "-p ep9_intl -p ep9_temporal ", "-p ep9_intl "), "packages: build + test leaves ep9_temporal out");
  // ep9_frontend runs by target kind: each kind must be there, with no filter.
  for (const [from, to] of [
    [" --test '*' --bins --examples", " --test '*' --bins"],
    [" --test '*' --bins --examples", " --test stack_holes --bins --examples"],
    [" --test '*' --bins --examples", " --test '*' --bins --examples -- slow"],
    ["-p ep9_frontend --lib && cargo", "-p ep9_frontend --lib -- depth_tests && cargo"],
    ["-p ep9_frontend --doc\n", "-p ep9_frontend --doc --no-run\n"],
  ]) {
    red(broken("ci", from, to), "packages: build + test leaves ep9_frontend out");
  }
  // The crates of the root join (ep9_rt and its 2 parts) run in the rt job: only `jobs` sees it.
  red(broken("ci", out, `${out}--exclude ep9_rt `, 2), "jobs: the job build-test has this step");
});

const row = (name, os, more) => JSON.stringify({ name, os, ...more });

test("shards: 1..n, each once, with one n for each target, in both forms of `only`", () => {
  const win = (shard, shards = 14) => row("windows-x64", "windows-2025", { shard, shards });
  // windows-x64 is in both forms, so its fault is there 2 times.
  for (const [from, to] of [
    [`,\n            ${win(14)}`, ""],
    [win(14), win(13)],
    [win(14), win(14, 12)],
  ]) {
    const faults = check(broken("ci", from, to)).filter((f) => !f.startsWith("count: "));
    assert.deepEqual(faults.map((f) => f.split(" has ")[0]), ["shards: only=all: windows-x64", "shards: only=only: windows-x64"]);
  }
  red(broken("ci", `            ${row("linux-arm64", "ubuntu-24.04-arm", { shard: 4, shards: 7 })},\n`, ""), "shards: only=all: linux-arm64 has the shards 1 2 3 5 6 7 of 7");
  // The second shard of a macOS job.
  const mac = (shard2) => row("macos-arm64", "macos-15", { shard: 10, ...(shard2 && { shard2 }), shards: 20 });
  red(broken("ci", mac(20), mac()), "shards: only=all: macos-arm64 has the shards 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 of 20");
  red(broken("ci", mac(20), mac(19)), "shards: only=all: macos-arm64 has the shards 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 19 of 20");
});

test("matrix: each part is in exactly 1 row of each target, and has a step", () => {
  const mac = (parts) => row("macos-arm64", "macos-15", { parts });
  const all = ["ep9_builtins", "text and numbers", "T-A"];
  red(broken("ci", mac(all), mac(all.slice(0, 2))), 'matrix: builtins, only=all: macos-arm64 has the part "T-A" 0 times, want 1');
  red(broken("ci", mac(all), mac([...all, "xtask"])), 'matrix: builtins, only=all: macos-arm64 has the part "xtask" 2 times, want 1');
  red(broken("ci", mac(all), mac([...all, "T-B"])), 'matrix: builtins, only=all: macos-arm64 has the part "T-B" 1 times, want 0');
  red(broken("ci", `            ${mac(["level 0", "xtask"])},\n`, `            ${mac(["level 0"])},\n`), 'matrix: builtins, only=all: macos-arm64 has the part "xtask" 0 times, want 1');
  // A row with another machine, a job without a target.
  red(broken("ci", mac(all), row("macos-arm64", "ubuntu-24.04", { parts: all })), "matrix: builtins, only=all: macos-arm64 runs on ubuntu-24.04, want macos-15");
  const arm = (parts) => row("linux-arm64", "ubuntu-24.04-arm", { parts });
  const lines = [["ep9_vm and ep9_frontend"], ["ep9_builtins"], ["ep9_vm with jit", "ep9_tier", "ep9_opt"]].map((p) => `            ${arm(p)},`);
  // The last row of the group has the end of the first text behind it.
  const group = `${lines.slice(0, 2).join("\n")}\n${lines[2]}`;
  red(broken("ci", group, ""), "matrix: release-tests, only=all: 3 targets, want 4");
  // A dispatch with `only` reads the second group alone.
  const x64 = row("linux-x64", "ubuntu-24.04", { job: "Zen 3 report" });
  assert.deepEqual(
    check(broken("ci", x64, x64.replace("Zen 3 report", "spike gates"))).filter((f) => !f.startsWith("count: ")).map((f) => f.split(" times")[0]),
    ["all", "only"].flatMap((form) => ['"spike gates" 2', '"Zen 3 report" 0'].map((p) => `matrix: spikes, only=${form}: linux-x64 has the part ${p}`)),
  );
  // A step that asks for a part that no row has, and a part with no step.
  const faults = check(broken("ci", "contains(matrix.parts, 'level 0')", "contains(matrix.parts, 'level0')")).filter((f) => !f.startsWith("jobs: "));
  assert.deepEqual(faults, ['matrix: builtins: a step asks for the part "level0", which no row has', 'matrix: builtins: no step has the part "level 0"']);
  const rx = "      - name: rx-compare tests\n        if: ${{ !cancelled() && matrix.part == 'debug' }}\n";
  red(broken("ci", rx, rx.replace("debug", "debugs")), 'matrix: rx1: a step asks for the part "debugs"');
  red(broken("ci", "        part: [1, 2, 3]\n", "        part: [1, 2]\n"), "matrix: fp-check has the parts 1 2 of 3");
});

/** Each row of `name` in `job` runs on `os`. */
function moved(job, name, os) {
  const from = REAL.ci.indexOf(`\n  ${job}:\n`);
  const to = REAL.ci.indexOf("\n    steps:\n", from);
  const rows = REAL.ci.slice(from, to).replaceAll(new RegExp(`("name":"${name}","os":)"[^"]*"`, "g"), `$1"${os}"`);
  return { ...REAL, ci: REAL.ci.slice(0, from) + rows + REAL.ci.slice(to) };
}

test("shards, matrix: a target runs on its own machine, also when all its rows agree on another one", () => {
  for (const job of ["test262-gc", "feature-matrix", ...Object.keys(PARTS)]) {
    const rule = job === "test262-gc" ? "shards" : "matrix";
    const faults = check(moved(job, "windows-x64", "ubuntu-24.04"));
    assert.deepEqual(faults, ["all", "only"].map((form) => `${rule}: ${job}, only=${form}: windows-x64 runs on ubuntu-24.04, want windows-2025`));
  }
});

test("matrix: each run step of a split job names its part, and only a part that is there", () => {
  // A step that another branch adds to a split job, as release tests (ep9_opt) came: no conflict, no part.
  for (const [job, before] of [
    ["test262", "      - name: test262 exec\n"],
    ["spikes", "      - name: SP-GC gate\n"],
    ["small-gates", "      - name: ep9_vm handlers\n"],
    ["builtins", "      - name: xtask tests\n"],
    ["release-tests", "      - name: release tests (ep9_opt)\n"],
    ["test262-t1", "      - name: test262 exec, forced T1\n"],
    ["rx1", "      - name: rx-compare tests\n"],
    ["rt", "      - name: cold.mjs and g13.mjs tests (fake engines)\n"],
  ]) {
    const want = (name) => `matrix: ${job}: the step "${name}" names no part in its \`if\``;
    const own = "cargo xtask new-check";
    red(broken("ci", before, `      - name: new tests\n        if: \${{ !cancelled() }}\n        run: ${own}\n${before}`), want("new tests"));
    red(broken("ci", before, `      - run: ${own}\n${before}`), want(own));
    red(broken("ci", before, `      - { name: new tests, run: ${own} }\n${before}`), want("new tests"));
    // Set-up needs no part, but a test behind it does.
    assert.deepEqual(check(broken("ci", before, `      - run: bash scripts/sync-oxc.sh\n${before}`)), []);
    red(broken("ci", before, `      - run: bash scripts/sync-oxc.sh && ${own}\n${before}`), want("bash scripts/sync-oxc.sh"));
  }
  const url = "      - name: ep9_url (fmt, clippy, rustdoc, tests in debug and release)\n        if: ${{ !cancelled() && matrix.leg == 'debug' }}\n";
  red(broken("ci", url, url.replace("debug' }}", "debug2' }}")), 'matrix: rt: a step asks for the part "debug2", which no row has');
  // A part that only a cache line names has no step.
  const zen = "      - name: SP-Dispatch Zen 3 branchy report (x64)\n        if: ${{ !cancelled() && matrix.job == 'Zen 3 report' }}\n";
  red(broken("ci", zen, zen.replace("Zen 3 report'", "spike gates'")), 'matrix: spikes: no step has the part "Zen 3 report"');
});

test("matrix: every set of the feature matrix is there with and without its slow test", () => {
  const win = (part, args) => row("windows-x64", "windows-2025", { part, args });
  const rest = win("jitless, aot, ep9c, the rest", "--set jitless --set aot --set ep9c --slow skip");
  for (const [from, to] of [
    [`,\n            ${rest}`, ""],
    [rest, rest.replace("--set aot ", "")],
    [rest, rest.replace(" --slow skip", "")],
    [rest, rest.replace("--slow skip", "--slow only")],
  ]) {
    const faults = check(broken("ci", from, to)).filter((f) => !f.startsWith("count: "));
    assert.ok(faults.length >= 2 && faults.every((f) => f.startsWith("matrix: feature-matrix, only=")), faults.join("\n"));
  }
  // A new set of the tool, and a new set with the slow test, need a row on each target. The row
  // of macos-arm64 with `--slow skip` alone runs a new set already.
  const set = '    ("default", &["-p", "ep9_cli"]),\n';
  assert.equal(check(broken("features", set, `${set}    ("new", &["-p", "ep9_new"]),\n`)).length, 5);
  assert.equal(check(broken("features", '["default", "jitless"];', '["default", "jitless", "aot"];')).length, 6);
});

test("count: the header has the number of the jobs, within the limits", () => {
  const { jobs, mac } = countJobs(REAL.ci);
  red(broken("ci", `${jobs} jobs (${mac} on macOS)`, `${jobs + 1} jobs (${mac} on macOS)`), `count: the header must say "${jobs} jobs (${mac} on macOS)" once`);
  const parts = row("macos-arm64", "macos-15", { parts: ["level 0", "xtask"] });
  const two = [["level 0"], ["xtask"]].map((p) => row("macos-arm64", "macos-15", { parts: p })).join(", ");
  const more = broken("ci", parts, two);
  more.ci = more.ci.replace(`${jobs} jobs (${mac} on macOS)`, `${jobs + 1} jobs (${mac + 1} on macOS)`);
  assert.equal(mac, 28);
  red(more, `count: ${mac + 1} jobs on macOS, at most 28`);
  // Every job of the file has a matrix that rowsOf can read, for a pull request.
  for (const [job, lines] of Object.entries(jobsOf(REAL.ci))) assert.ok(rowsOf(lines, "all")?.length > 0, job);
  assert.deepEqual(rowsOf(jobsOf(REAL.ci).rt, "only").length, 7);
  assert.equal(rowsOf(["    matrix:", "      include: ${{ fromJSON(needs.x.outputs.y) }}", "    steps: "], "all"), null);
  for (const { on } of Object.values(PARTS)) assert.ok(Object.values(on).every((t) => t.length > 0));
});

/** The text of ci.yml from `from` to the end of `to`. */
function part(from, to) {
  const i = REAL.ci.indexOf(from);
  const j = REAL.ci.indexOf(to, i);
  assert.ok(i >= 0 && j > i, `${from} ... ${to}`);
  return REAL.ci.slice(i, j + to.length);
}

// Each change takes a run away (or makes it smaller) and leaves ci.yml a correct workflow.
test("jobs: a guarded step or job head does not change without JOBS", () => {
  const inPart = (name) => `        if: \${{ !cancelled() && contains(matrix.parts, '${name}') }}\n`;
  const level0 = `      - name: opt-level 0, the ep9_vm lib and ep9_heap\n${inPart("level 0")}`;
  const xtask = `      - name: xtask tests\n${inPart("xtask")}`;
  const vm = "cargo test --locked -p ep9_vm --features jit,fastdiff-hits --lib";
  const serial = " && cargo test --release --locked -p ep9_builtins --test all_serial -- --test-threads=1";
  const rtDebug = "run: cargo --config .github/ci-debug-fast.toml test --locked -p ep9_rt\n";
  const jobHead = (name) => part(`\n  ${name}:\n`, "    steps:\n");
  for (const [job, from, to] of [
    ["builtins", level0, level0.replace(/if: .*/, "if: false")],
    ["builtins", level0, level0.replace("!cancelled()", "!cancelled() && runner.os != 'Windows'")],
    ["builtins", level0, `${level0}        env: { CARGO_PROFILE_DEV_DEBUG_ASSERTIONS: "false" }\n`],
    ["builtins", level0, `${level0}        continue-on-error: true\n`],
    ["builtins", `${vm} && cargo test --locked -p ep9_heap`, vm],
    ["builtins", `${vm} &&`, `${vm} -- tests::json_members &&`],
    ["builtins", xtask, xtask.replace("!cancelled()", "!cancelled() && runner.os == 'Linux'")],
    ["builtins", xtask, xtask.replace(/if: .*/, "if: false")],
    ["builtins", "run: cargo test --locked -p xtask\n", "run: cargo test --locked -p xtask gc_lint\n"],
    ["builtins", "run: cargo test --locked -p xtask\n", "run: cargo test --locked -p xtask || true\n"],
    ["builtins", "-p ep9_builtins --features ep9_vm/jit,ep9_vm/rx2 --locked", "-p ep9_builtins --features ep9_vm/jit --locked"],
    ["builtins", "- name: T-A measure_forms (debug)\n", "- name: T-A\n"],
    ["builtins", "cargo test --locked -p ep9_frontend --lib probe::measure_forms", "cargo test --locked -p ep9_frontend --lib probe::nothing"],
    ["test262", part("      - { name: T-A measure_forms (release)", "\n"), ""],
    ["test262-gc", "for shard in $SHARDS; do", "for shard in ${SHARDS%% *}; do"],
    ["test262-gc", "SHARDS: ${{ matrix.shard }} ${{ matrix.shard2 }}\n", "SHARDS: ${{ matrix.shard }}\n"],
    ["test262-gc", '          done\n          exit "$rc"\n      # The --exec-gc', "          done\n      # The --exec-gc"],
    ["test262-gc", "if: ${{ always() && matrix.shard2 }}", "if: ${{ false }}"],
    ["exit-input-files", "for t in macos-arm64 linux-x64 linux-arm64 windows-x64; do", "for t in macos-arm64 linux-x64 linux-arm64; do"],
    ["exit-input-files", "path: joined/windows-x64/", "path: joined/linux-x64/"],
    ["release-tests", "run: cargo test --release --locked -p ep9_opt\n", "run: cargo test --release --locked -p ep9_opt --lib\n"],
    ["build-test", "ep9_vm/fastdiff-hits --locked' } #", "ep9_vm/fastdiff-hits --locked -- native' } #"],
    ["build-test", "- name: spike-native tests (ep9_vm)\n", '- name: spike-native tests (ep9_vm)\n        env: { RUSTFLAGS: "-C opt-level=3" }\n'],
    ["release-tests", serial, ""],
    ["release-tests", " --lib --test all &&", " --lib &&"],
    ["release-tests", " && cargo test --release --locked -p ep9_builtins --doc", ""],
    ["release-tests", "run: cargo test --release --locked -p ep9_tier -p ep9_rx2 #", "run: cargo test --release --locked -p ep9_tier #"],
    ["release-tests", "-p ep9_frontend --features ep9_vm/fastdiff-hits #", "-p ep9_frontend #"],
    ["no-jit-units", '          EP9_EXPECT_NO_JIT: "1"\n', '          EP9_EXPECT_NO_JIT: "0"\n'],
    ["miri", "'--only' || '--skip' }} url\n", "'--only' || '--only' }} url\n"],
    ["rx1", "run: cargo test --locked --release -p ep9_vm --features rx1 --lib regexp\n", "run: cargo test --locked --release -p ep9_vm --features rx1 --lib regexp_rx1\n"],
    ["small-gates", "run: cargo test -p ep9_vm --locked --lib tests::calls\n", "run: cargo test -p ep9_vm --locked --lib tests::calls::a\n"],
    ["fp-check", "--part ${{ matrix.part }}/3\n", "--part 1/${{ matrix.part }}\n"],
    ["rt", rtDebug, "run: true\n"],
    ["rt", "test --locked -p ep9_cli --test run -- --include-ignored", "test --locked -p ep9_cli --test run"],
    ["rt", "-p ep9_cli --no-default-features --test run -- --include-ignored", "-p ep9_cli --no-default-features --test run --no-run"],
    ["rt", "run: cargo test --locked -p ep9_rt --release ${{ matrix.target.name == 'macos-arm64' && '-j 1' || '-j 2' }}\n", "run: cargo test --locked -p ep9_rt --release --lib ${{ matrix.target.name == 'macos-arm64' && '-j 1' || '-j 2' }}\n"],
    ["feature-matrix", "feature-matrix ${{ matrix.args }}\n", "feature-matrix ${{ matrix.args }} --step clippy\n"],
    ["snapshot", " && target/dev-opt/ep9 snapshot check\n", "\n"],
    ["snapshot", "          EP9_SNAPSHOT: check\n", "          EP9_SNAPSHOT: off\n"],
    ["snapshot", "run: cargo xtask snapshot --profile dev-opt --locked\n", "run: cargo build -p ep9_cli --profile dev-opt --locked\n"],
    ["lib-types", "run: cargo xtask lib-types\n", "run: cargo xtask lib-types || true\n"],
    ["aot-gate", "- name: The release ep9\n        run: cargo build --release --locked", "- name: The release ep9\n        run: cargo build --locked"],
  ]) {
    const faults = check(broken("ci", from, to)).filter((f) => f.startsWith("jobs: "));
    assert.equal(faults.length, 1, faults.join("\n"));
    assert.ok(faults[0].startsWith(`jobs: the job ${job} has this step of JOBS 0 times`), faults[0]);
  }
  // The step runs in another job of the split, on fewer targets, or not at all.
  const at = (name, cond) => `      - name: ${name}\n        if: \${{ !cancelled() && ${cond} }}\n`;
  const exec = at("test262 exec", "matrix.job == 'test262 parse + exec' && steps.sync.outcome == 'success'");
  const gate = at("SP-GC gate", "matrix.job == 'spike gates'");
  const http = at("ep9_http (fmt, clippy, rustdoc, tests in debug and release)", "matrix.leg == 'debug'");
  const rx = at("RX0 against RX1 on the test262 and mjsunit regexps (release)", "matrix.part == 'release'");
  const aot = at("Ahead-of-time code in ep9 against node", "((matrix.leg == 'release' && matrix.target.name == 'macos-arm64') || matrix.leg == 'release run')");
  const kernels = at("kernels", "contains(matrix.parts, 'kernels')");
  for (const [job, name, from, to] of [
    ["test262", "test262 exec", `${exec}        run: '"$RUNNER_TEMP/ep9-test262" exec --json test262-exec.json'\n`, ""],
    ["test262", "test262 exec", exec, exec.replace(" }}", " && matrix.name == 'windows-x64' }}")],
    ["spikes", "SP-GC gate", gate, gate.replace("spike gates", "Zen 3 report")],
    ["rt", "ep9_http (fmt, clippy, rustdoc, tests in debug and release)", http, http.replace(" }}", " && matrix.target.name == 'linux-x64' }}")],
    ["rx1", "RX0 against RX1 on the test262 and mjsunit regexps (release)", rx, rx.replace("== 'release'", "== 'debug'")],
    ["rt", "Ahead-of-time code in ep9 against node", aot, aot.replace(" || matrix.leg == 'release run'", "")],
    ["small-gates", "kernels", kernels, kernels.replace(" }}", " && matrix.name == 'linux-x64' }}")],
  ]) {
    red(broken("ci", from, to), `jobs: the job ${job} must have the step "${name}" once`);
  }
  // Another version of an action is no fault.
  assert.deepEqual(check({ ...REAL, ci: REAL.ci.replaceAll(/(actions\/(?:up|down)load-artifact)@[0-9a-f]{40}/g, `$1@${"0".repeat(40)}`) }), []);
  for (const [job, from, to] of [
    ["build-test", "\"linux-arm64\",\"os\":\"ubuntu-24.04-arm\"}, {\"name\":\"windows-x64\",\"os\":\"windows-2025\"}", "\"linux-arm64\",\"os\":\"ubuntu-24.04-arm\"}"],
    ["builtins", "inputs.only != 'windows-x64,linux-x64' && '", "inputs.only == 'x' && '"],
    ["miri", "lanes: [ep9_url, all but ep9_url]", "lanes: [ep9_url]"],
    ["rt", "            target: { name: windows-x64, os: windows-2025 }\n", ""],
    ["builtins", "    steps:\n", "    continue-on-error: true\n    steps:\n"],
    ["release-tests", "    if: ${{ !cancelled()", "    if: ${{ false && !cancelled()"],
    ["no-jit-units", "    steps:\n", '    env: { RUSTFLAGS: "-O" }\n    steps:\n'],
    ["rt", "leg: [debug, jitless, release]", "leg: [debug, release]"],
    ["aot-gate", ', {"name":"linux-arm64","os":"ubuntu-24.04-arm"}', ""],
  ]) {
    const head = jobHead(job);
    assert.equal(head.split(from).length, 2, `${job}: ${from}`);
    const faults = check(broken("ci", head, head.replace(from, () => to))).filter((f) => f.startsWith("jobs: "));
    assert.equal(faults.length, 1, faults.join("\n"));
    assert.ok(faults[0].startsWith(`jobs: the head of the job ${job} is not the one of JOBS`), faults[0]);
  }
  // A new timeout is no fault.
  assert.deepEqual(check(broken("ci", "    timeout-minutes: 195\n", "    timeout-minutes: 80\n")), []);
});

test("level0: the profile and an opt-level by env are only where they may be", () => {
  const fast = "cargo --config .github/ci-debug-fast.toml ";
  red(broken("ci", "run: cargo xtask feature-matrix ", `run: ${fast}xtask feature-matrix `), "level0: the job feature-matrix uses");
  const env = '  CARGO_TERM_COLOR: always\n';
  red(broken("ci", env, `${env}  CARGO_PROFILE_DEV_OPT_LEVEL: "1"\n`), "level0: CARGO_PROFILE_DEV_OPT_LEVEL is set 2 times");
});

test("skips: each skipped test has an open item, and each item a skipped test", () => {
  const cmd = "cargo test --locked -p ep9_rx1 --test parse_equality -- --ignored";
  red(broken("ci", cmd, `${cmd} --skip tests::strings::a`), "skips: the job test262 skips tests::strings::a");
  // No test is skipped today, so the item is made up: first with no skip, then with one.
  SKIPPED["tests::strings::a"] = "AN-OPEN-ITEM";
  try {
    red(REAL, "skips: no command skips tests::strings::a now");
    assert.deepEqual(check(broken("ci", cmd, `${cmd} --skip tests::strings::a`)), []);
  } finally {
    delete SKIPPED["tests::strings::a"];
  }
});

test("yaml: no a::b without quotes in a step in { }", () => {
  const value = /run: '(rc=0; cargo test [^']*)' \}/.exec(REAL.ci);
  const at = REAL.ci.slice(0, value.index).split("\n").length;
  red(broken("ci", value[0], `run: ${value[1]} }`), `yaml: line ${at}: put the value with "probe::measure_forms"`);
});
