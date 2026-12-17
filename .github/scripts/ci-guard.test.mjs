// node --test .github/scripts/ci-guard.test.mjs
// Each rule of ci-guard.mjs: the real tree is green, and the same files with 1 fault are red.
import assert from "node:assert/strict";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { check, load, SKIPPED } from "./ci-guard.mjs";

const REAL = load(path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../.."));

/** The real input with `from` (there exactly once) changed to `to` in `file` ("ci" or "toml"). */
function broken(file, from, to) {
  assert.equal(REAL[file].split(from).length, 2, `the fixture text is there once: ${from}`);
  return { ...REAL, [file]: REAL[file].replace(from, () => to) };
}

/** `input` has exactly 1 fault that starts with `want`. The rule `jobs` also sees each change of a
 *  step of JOBS; the tests of the other rules leave those faults out. */
function red(input, want) {
  const faults = check(input).filter((f) => want.startsWith("jobs: ") || !f.startsWith("jobs: "));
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
  red(broken("ci", "--exclude xtask ", "--exclude xtask --exclude ep9_bytecode "), "packages: build + test leaves ep9_bytecode out");
  red(broken("ci", "--exclude xtask ", ""), "packages: xtask runs in build + test and again in builtins");
  red(broken("ci", "run: cargo test --locked -p xtask\n", "run: cargo test --locked -p xtask --lib\n"), "packages: build + test leaves xtask out");
  red(broken("ci", "run: cargo test --locked -p xtask\n", "run: cargo test --locked -p xtask -- gc_lint\n"), "packages: build + test leaves xtask out");
  red(broken("ci", "run: cargo test --locked -p xtask\n", "run: cargo test --locked -p xtask --no-run\n"), "packages: build + test leaves xtask out");
  // The crates of the root join (ep9_rt and its 2 parts) run in the rt job: only `jobs` sees it.
  red(broken("ci", "--exclude xtask ", "--exclude xtask --exclude ep9_rt "), "jobs: the job build-test has this step");
});

test("shards: 1..n with one n for each target, in both forms of `only`", () => {
  const row = (name, os, shard, n) => `{"target":{"name":"${name}","os":"${os}"},"shard":${shard},"shards":${n}}`;
  // windows-x64 is in both forms, so its fault is there 2 times.
  const win8 = row("windows-x64", "windows-2025", 8, 8);
  for (const [from, to] of [
    [`, ${win8}`, ""],
    [win8, win8.replace('"shard":8', '"shard":7')],
    [win8, win8.replace('"shards":8', '"shards":6')],
  ]) {
    const faults = check(broken("ci", from, to));
    assert.deepEqual(faults.map((f) => f.split(" has ")[0]), ["shards: only=all: windows-x64", "shards: only=only: windows-x64"]);
  }
  red(broken("ci", `, ${row("linux-arm64", "ubuntu-24.04-arm", 4, 4)}`, ""), "shards: only=all: linux-arm64 has the shards 1 2 3 of 4,4,4");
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
  const always = "        if: ${{ !cancelled() }}\n";
  const level0 = `      - name: opt-level 0, the ep9_vm lib and ep9_heap\n${always}`;
  const xtask = `      - name: xtask tests\n${always}`;
  const vm = "cargo test --locked -p ep9_vm --features jit,fastdiff-hits --lib";
  const serial = " && cargo test --release --locked -p ep9_builtins --test all_serial -- --test-threads=1";
  const rtDebug = "run: cargo --config .github/ci-debug-fast.toml test --locked -p ep9_rt\n";
  const jobHead = (name) => part(`\n  ${name}:\n`, "    steps:\n");
  for (const [job, from, to] of [
    ["builtins", level0, level0.replace("${{ !cancelled() }}", "false")],
    ["builtins", level0, level0.replace("!cancelled()", "!cancelled() && runner.os != 'Windows'")],
    ["builtins", level0, `${level0}        env: { CARGO_PROFILE_DEV_DEBUG_ASSERTIONS: "false" }\n`],
    ["builtins", level0, `${level0}        continue-on-error: true\n`],
    ["builtins", `${vm} && cargo test --locked -p ep9_heap`, vm],
    ["builtins", `${vm} &&`, `${vm} -- tests::json_members &&`],
    ["builtins", xtask, xtask.replace("!cancelled()", "!cancelled() && runner.os == 'Linux'")],
    ["builtins", xtask, xtask.replace("${{ !cancelled() }}", "false")],
    ["builtins", "run: cargo test --locked -p xtask\n", "run: cargo test --locked -p xtask gc_lint\n"],
    ["builtins", "run: cargo test --locked -p xtask\n", "run: cargo test --locked -p xtask || true\n"],
    ["builtins", "-p ep9_builtins --features ep9_vm/jit --locked", "-p ep9_builtins --locked"],
    ["builtins", "- name: T-A measure_forms (debug)\n", "- name: T-A\n"],
    ["builtins", "cargo test --locked -p ep9_frontend --lib probe::measure_forms", "cargo test --locked -p ep9_frontend --lib probe::nothing"],
    ["test262", part("      - { name: T-A measure_forms (release)", "\n"), ""],
    ["build-test", "ep9_vm/fastdiff-hits --locked' } #", "ep9_vm/fastdiff-hits --locked -- native' } #"],
    ["build-test", "- name: spike-native tests (ep9_vm)\n", '- name: spike-native tests (ep9_vm)\n        env: { RUSTFLAGS: "-C opt-level=3" }\n'],
    ["release-tests", serial, ""],
    ["release-tests", " --lib --test all &&", " --lib &&"],
    ["release-tests", part(" && cargo test --release --locked -p ep9_builtins --lib", "--doc"), ""],
    ["release-tests", "-p ep9_frontend --features ep9_vm/fastdiff-hits &&", "-p ep9_frontend &&"],
    ["no-jit-units", '          EP9_EXPECT_NO_JIT: "1"\n', '          EP9_EXPECT_NO_JIT: "0"\n'],
    ["miri", "run: bash scripts/miri.sh\n", "run: echo\n"],
    ["rt", rtDebug, "run: true\n"],
    ["rt", "test --locked -p ep9_cli --test run -- --include-ignored", "test --locked -p ep9_cli --test run"],
    ["rt", "-p ep9_cli --no-default-features --test run -- --include-ignored", "-p ep9_cli --no-default-features --test run --no-run"],
    ["feature-matrix", "run: cargo xtask feature-matrix\n", "run: cargo xtask feature-matrix --set default\n"],
  ]) {
    red(broken("ci", from, to), `jobs: the job ${job} has this step of JOBS 0 times`);
  }
  for (const [job, from, to] of [
    ["builtins", "\"linux-arm64\",\"os\":\"ubuntu-24.04-arm\"}, {\"name\":\"windows-x64\",\"os\":\"windows-2025\"}", "\"linux-arm64\",\"os\":\"ubuntu-24.04-arm\"}"],
    ["builtins", "    steps:\n", "    continue-on-error: true\n    steps:\n"],
    ["release-tests", "    if: ${{ !cancelled()", "    if: ${{ false && !cancelled()"],
    ["no-jit-units", "    steps:\n", '    env: { RUSTFLAGS: "-O" }\n    steps:\n'],
    ["rt", "leg: [debug, jitless, release]", "leg: [debug, release]"],
  ]) {
    const head = jobHead(job);
    assert.equal(head.split(from).length, 2, `${job}: ${from}`);
    red(broken("ci", head, head.replace(from, () => to)), `jobs: the head of the job ${job} is not the one of JOBS`);
  }
  // A new timeout is no fault.
  assert.deepEqual(check(broken("ci", "    timeout-minutes: 205\n", "    timeout-minutes: 80\n")), []);
});

test("level0: the profile and an opt-level by env are only where they may be", () => {
  const fast = "cargo --config .github/ci-debug-fast.toml ";
  red(broken("ci", "run: cargo xtask feature-matrix\n", `run: ${fast}xtask feature-matrix\n`), "level0: the job feature-matrix uses");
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
