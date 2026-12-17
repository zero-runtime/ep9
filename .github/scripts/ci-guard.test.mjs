// node --test .github/scripts/ci-guard.test.mjs
// Each rule of ci-guard.mjs: the real tree is green, and the same files with 1 fault are red.
import assert from "node:assert/strict";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { check, load } from "./ci-guard.mjs";

const REAL = load(path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../.."));

/** The real input with `from` (there exactly once) changed to `to` in `file` ("ci" or "toml"). */
function broken(file, from, to) {
  assert.equal(REAL[file].split(from).length, 2, `the fixture text is there once: ${from}`);
  return { ...REAL, [file]: REAL[file].replace(from, () => to) };
}

/** `input` has exactly 1 fault, and its text holds `want`. */
function red(input, want) {
  const faults = check(input);
  assert.equal(faults.length, 1, faults.join("\n"));
  assert.ok(faults[0].includes(want), faults[0]);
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
  // The crates of the root join (ep9_rt and its 2 parts) run in the rt job.
  assert.deepEqual(check(broken("ci", "--exclude xtask ", "--exclude xtask --exclude ep9_rt ")), []);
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

test("level0: the level 0 runs are there and do not use the profile", () => {
  const fast = "cargo --config .github/ci-debug-fast.toml ";
  red(broken("ci", "run: cargo xtask feature-matrix\n", `run: ${fast}xtask feature-matrix\n`), "level0: the job feature-matrix uses");
  red(broken("ci", "run: cargo test -p ep9_vm --features spike-native --locked native", `run: ${fast}test -p ep9_vm --features spike-native --locked native`), 'level0: the step "spike-native tests (ep9_vm)" uses');
  red(broken("ci", "- name: T-A measure_forms (debug)\n", "- name: T-A\n"), 'level0: the job builtins has no test step "T-A measure_forms (debug)"');
});

test("skips: a skipped test runs in the opt-level 0 steps", () => {
  const cmd = "cargo test --locked -p ep9_rx1 --test parse_equality -- --ignored";
  red(broken("ci", cmd, `${cmd} --skip tests::strings::a`), "skips: the job test262 skips tests::strings::a");
  const skip = broken("ci", cmd, `${cmd} --skip tests::json_members::a`);
  assert.deepEqual(check(skip), []);
  // Without its filter, macos-arm64 and windows-x64 do not run it at level 0.
  const faults = check({ ...skip, ci: skip.ci.replace(" tests::json_members tests::support", " tests::support") });
  assert.ok(faults.includes("skips: the job test262 skips tests::json_members::a, and the opt-level 0 steps do not run it on every target"), faults.join("\n"));
});
