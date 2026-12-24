// node --test .github/scripts/rx-compare.test.mjs
// The RX1 check of the test262 RegExp dirs (rx-compare.mjs) with fake exec summaries and a fake
// cargo (written here): no ep9 build and no test262 checkout needed. ci.yml runs it in the job
// rx1, before the real compare.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { compare, DIRS, InputError, markdown, ok, parseArgs, readRun, report, runArgs } from "./rx-compare.mjs";

const SCRIPT = path.join(path.dirname(fileURLToPath(import.meta.url)), "rx-compare.mjs");

/** One file per dir, plus a second RegExp file. */
const FILES = [...DIRS.map((d) => `${d}a.js`), "test/built-ins/RegExp/b.js"].sort();

/** An exec summary of a filtered run: `fail` and `infra` name the paths that did not pass. */
function summary(features, { fail = [], infra = [], files = FILES } = {}) {
  return {
    command: "exec",
    features,
    run_paths: files,
    results: [
      ...fail.map((p) => ({ path: p, status: "fail", cause: "Test262Error", detail: `fails: ${p}` })),
      ...infra.map((p) => ({ path: p, status: "infra", cause: "timeout", detail: "timeout in test" })),
    ],
  };
}

const RX0 = ["jit", "rx0"];
const RX1 = ["jit", "rx1"];
const B = "test/built-ins/RegExp/b.js";
const M = "test/built-ins/String/prototype/match/a.js";

test("equal runs pass; the counts are per file", () => {
  const c = compare(readRun(summary(RX0, { fail: [B] }), "rx0"), readRun(summary(RX1, { fail: [B] }), "rx1"));
  assert.deepEqual([c.files, c.rx0Pass, c.rx1Pass, c.lost.length, c.gained.length, c.infra.length], [10, 9, 9, 0, 0, 0]);
  assert.ok(ok(c));
  assert.match(report(c), /files 10, RX0 pass 9, RX1 pass 9, RX0-pass-RX1-fail 0, RX1-only pass 0, infrastructure results 0\nrx-compare: PASS$/);
});

test("a file that passes with RX0 and fails with RX1 fails the check", () => {
  const c = compare(readRun(summary(RX0), "rx0"), readRun(summary(RX1, { fail: [M] }), "rx1"));
  assert.equal(ok(c), false);
  assert.deepEqual(c.lost.map((l) => l.path), [M]);
  assert.match(report(c), new RegExp(`RX1 FAIL ${M} \\(RX0 pass\\): Test262Error: fails: ${M}\nrx-compare: FAIL$`));
  assert.match(markdown(c), /Pass with RX0, fail with RX1:\n\n- `test\/built-ins\/String\/prototype\/match\/a.js` \(Test262Error\)/);
});

test("a file that passes only with RX1 is printed, not a failure", () => {
  const c = compare(readRun(summary(RX0, { fail: [B, M] }), "rx0"), readRun(summary(RX1, { fail: [B] }), "rx1"));
  assert.ok(ok(c));
  assert.deepEqual([c.rx0Pass, c.rx1Pass, c.gained.map((g) => g.path)], [8, 9, [M]]);
  assert.match(report(c), new RegExp(`RX1 ONLY PASS ${M} \\(RX0: Test262Error\\)`));
});

test("an infrastructure result in either run fails the check", () => {
  for (const [a, b] of [
    [{ infra: [B] }, {}],
    [{}, { infra: [B] }],
    [{ infra: [B] }, { infra: [B] }],
  ]) {
    const c = compare(readRun(summary(RX0, a), "rx0"), readRun(summary(RX1, b), "rx1"));
    assert.equal(ok(c), false);
    assert.ok(c.infra.length >= 1);
    assert.match(report(c), /INFRA RX[01] test\/built-ins\/RegExp\/b\.js: timeout/);
  }
});

test("the builds must be an RX0 build and an RX1 build", () => {
  assert.throws(() => compare(readRun(summary(RX1), "a"), readRun(summary(RX1), "b")), /RX0 run has the feature rx1/);
  assert.throws(() => compare(readRun(summary(RX0), "a"), readRun(summary(RX0), "b")), /RX1 run lacks the feature rx1/);
  assert.throws(() => compare(readRun(summary([]), "a"), readRun(summary([]), "b")), /lacks the feature rx1 \(features: none\)/);
});

test("both runs must have run the same files, with a file of each dir", () => {
  const fewer = FILES.filter((p) => p !== B);
  assert.throws(() => compare(readRun(summary(RX0), "a"), readRun(summary(RX1, { files: fewer }), "b")), /ran other files \(10 and 9; only RX0: test\/built-ins\/RegExp\/b\.js/);
  const noAnnexB = FILES.filter((p) => !p.startsWith("test/annexB/"));
  assert.throws(
    () => compare(readRun(summary(RX0, { files: noAnnexB }), "a"), readRun(summary(RX1, { files: noAnnexB }), "b")),
    /no file of test\/annexB\/built-ins\/RegExp\/ ran/,
  );
});

test("an input that is not an exec summary of a filtered run is refused", () => {
  assert.throws(() => readRun(null, "x"), InputError);
  assert.throws(() => readRun({ command: "parse" }, "x"), /not an exec summary/);
  const full = summary(RX0);
  delete full.run_paths;
  assert.throws(() => readRun(full, "x"), /needs "features", "run_paths" and "results"/);
  const stray = summary(RX0);
  stray.results.push({ path: "test/other.js", status: "fail" });
  assert.throws(() => readRun(stray, "x"), /test\/other\.js has a result but is not in run_paths/);
  assert.throws(() => readRun({ ...summary(RX0), results: [{ status: "fail" }] }, "x"), /without "path"/);
});

test("a result status other than fail or infra is refused, so a listed pass cannot hide a lost file", () => {
  // The RX0 summary lists M as "pass" and RX1 fails it: read as "listed", M would count as an
  // RX0 failure and the lost file would not show.
  const rx0 = summary(RX0);
  rx0.results.push({ path: M, status: "pass", cause: "", detail: "" });
  assert.throws(() => readRun(rx0, "rx0"), /rx0: test\/built-ins\/String\/prototype\/match\/a\.js has the status "pass"/);
  for (const status of ["skip", "unsupported", "PASS", ""]) {
    const s = summary(RX1);
    s.results.push({ path: B, status });
    assert.throws(() => readRun(s, "rx1"), InputError, status);
  }
  assert.doesNotThrow(() => readRun(summary(RX0, { fail: [B], infra: [M] }), "rx0"));
});

test("the arguments", () => {
  assert.deepEqual(parseArgs(["a.json", "b.json"]).files, ["a.json", "b.json"]);
  const r = parseArgs(["--run", "--out-dir", "o", "--cargo", "c", "--timeout-s", "60", "--md", "m"]);
  assert.deepEqual([r.run, r.outDir, r.cargo, r.timeoutS, r.md], [true, "o", "c", 60, "m"]);
  assert.throws(() => parseArgs(["a.json"]), /give RX0\.json and RX1\.json/);
  assert.throws(() => parseArgs(["--run", "a.json"]), /takes no JSON file/);
  assert.throws(() => parseArgs(["--timeout-s", "0", "--run"]), /whole number/);
  assert.throws(() => parseArgs(["--bad"]), /unknown flag --bad/);
  assert.deepEqual(runArgs(false, "o/rx0.json").slice(0, 11), ["run", "--release", "--locked", "-p", "ep9_test262", "--features", "ep9_vm/rx0", "--", "exec", "--json", "o/rx0.json"]);
  assert.deepEqual(runArgs(true, "j").slice(5, 7), ["--features", "ep9_vm/rx1"]);
  assert.deepEqual(runArgs(true, "j").slice(-DIRS.length), DIRS);
});

/**
 * A fake cargo: it writes the exec summary of the build (RX1 when the arguments have
 * `--features ep9_vm/rx1`, else RX0 with the feature rx0) to the --json path and exits with
 * FAKE_EXIT_RX0 / FAKE_EXIT_RX1; FAKE_LOST names a file that only the RX1 run fails;
 * FAKE_SLEEP_RX1 = seconds to hang first.
 */
function fakeCargo(dir) {
  const files = JSON.stringify(FILES);
  const p = path.join(dir, "fake-cargo.mjs");
  writeFileSync(
    p,
    `#!/usr/bin/env node
import { writeFileSync } from "node:fs";
const a = process.argv.slice(2);
const rx1 = a.includes("ep9_vm/rx1");
const json = a[a.indexOf("--json") + 1];
const lost = process.env.FAKE_LOST;
const results = rx1 && lost ? [{ path: lost, status: "fail", cause: "Test262Error", detail: "d" }] : [];
if (rx1 && process.env.FAKE_SLEEP_RX1) await new Promise((r) => setTimeout(r, 1000 * Number(process.env.FAKE_SLEEP_RX1)));
writeFileSync(json, JSON.stringify({ command: "exec", features: rx1 ? ["jit", "rx1"] : ["jit", "rx0"], run_paths: ${files}, results }));
process.exit(Number(process.env[rx1 ? "FAKE_EXIT_RX1" : "FAKE_EXIT_RX0"] ?? 0));
`,
  );
  chmodSync(p, 0o755);
  return p;
}

function cli(args, env = {}) {
  return spawnSync(process.execPath, [SCRIPT, ...args], { encoding: "utf8", env: { ...process.env, ...env } });
}

test("the command line: compare mode, and --run with a fake cargo", (t) => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "rx-compare-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const a = path.join(dir, "a.json");
  const b = path.join(dir, "b.json");
  writeFileSync(a, JSON.stringify(summary(RX0)));
  writeFileSync(b, JSON.stringify(summary(RX1, { fail: [M] })));
  const md = path.join(dir, "summary.md");
  let r = cli([a, b, "--md", md]);
  assert.equal(r.status, 1, r.stdout + r.stderr);
  assert.match(r.stdout, /RX0-pass-RX1-fail 1/);
  assert.match(readFileSync(md, "utf8"), /Result: \*\*FAIL\*\*/);
  r = cli([a, a]);
  assert.equal(r.status, 2);
  assert.match(r.stderr, /RX1 run lacks the feature rx1/);
  const listedPass = summary(RX0);
  listedPass.results.push({ path: M, status: "pass" });
  writeFileSync(b, JSON.stringify(listedPass));
  r = cli([b, a]);
  assert.equal(r.status, 2, r.stdout + r.stderr);
  assert.match(r.stderr, /has the status "pass"/);
  writeFileSync(b, "{");
  r = cli([a, b]);
  assert.equal(r.status, 2);
  assert.match(r.stderr, /not JSON/);
  r = cli([a]);
  assert.equal(r.status, 2);

  const cargo = fakeCargo(dir);
  const out = path.join(dir, "out");
  r = cli(["--run", "--cargo", cargo, "--out-dir", out]);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /--features ep9_vm\/rx0 -- exec --json/);
  assert.match(r.stdout, /--features ep9_vm\/rx1 -- exec --json/);
  assert.match(r.stdout, /RX0-pass-RX1-fail 0, RX1-only pass 0, infrastructure results 0\nrx-compare: PASS/);
  // exit 1 of the runner (the failing set differs from the expectation file) is a run
  r = cli(["--run", "--cargo", cargo, "--out-dir", out], { FAKE_EXIT_RX1: "1", FAKE_LOST: M });
  assert.equal(r.status, 1, r.stdout + r.stderr);
  assert.match(r.stdout, /RX1 FAIL test\/built-ins\/String\/prototype\/match\/a\.js \(RX0 pass\)/);
  // exit 2 (an infrastructure error) is not a run
  r = cli(["--run", "--cargo", cargo, "--out-dir", out], { FAKE_EXIT_RX0: "2" });
  assert.equal(r.status, 2);
  assert.match(r.stderr, /the RX0 run exited 2/);
  // a run past the limit is killed
  r = cli(["--run", "--cargo", cargo, "--out-dir", out, "--timeout-s", "1"], { FAKE_SLEEP_RX1: "30" });
  assert.equal(r.status, 2);
  assert.match(r.stderr, /ran past 1 s: killed/);
  assert.match(r.stderr, /the RX1 run exited \(killed or not started\)/);
  r = cli(["--run", "--cargo", path.join(dir, "no-such-cargo"), "--out-dir", out]);
  assert.equal(r.status, 2);
  assert.match(r.stderr, /cannot start/);
});
