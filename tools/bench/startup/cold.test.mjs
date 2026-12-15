// node --test tools/bench/startup/cold.test.mjs
// The cold-start report of lane L5 (cold.mjs) with fake engines: no ep9 build needed. A fake
// engine is node running a small script that takes `-e 0`.
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";

import { cold, equalBuilds, orderOf, pairRatios, parseArgs, parseTime, report, runOnce, wallRounds } from "./cold.mjs";

function fakes(t) {
  const dir = mkdtempSync(path.join(os.tmpdir(), "ep9-cold-test-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const make = (name, body) => {
    const file = path.join(dir, `${name}.cjs`);
    writeFileSync(file, body);
    return { name, cmd: process.execPath, args: [file, "-e", "0"] };
  };
  return {
    ok: (name) => make(name, "if (process.argv[2] !== '-e' || process.argv[3] !== '0') process.exit(9);\n"),
    bad: (name) => make(name, "process.exit(1);\n"),
    talks: (name) => make(name, "console.log('hi');\n"),
  };
}

test("parseArgs: defaults and errors", () => {
  const o = parseArgs(["--ep9", "a", "--ep9rt", "b"]);
  assert.deepEqual([o.ep9, o.ep9rt, o.node, o.rounds, o.warmup, o.rssRuns, o.bench], ["a", "b", "node", 201, 5, 5, null]);
  assert.equal(parseArgs(["--ep9", "a", "--ep9rt", "b", "--rounds", "7"]).rounds, 7);
  assert.throws(() => parseArgs(["--ep9", "a"]), /--ep9rt are needed/);
  assert.throws(() => parseArgs(["--ep9", "a", "--ep9rt", "b", "--rounds", "x"]), /whole number/);
  assert.throws(() => parseArgs(["--ep9", "a", "--ep9rt", "b", "--nope", "1"]), /unknown argument/);
});

test("orderOf alternates the subject order", () => {
  const list = ["A", "B", "N"];
  assert.deepEqual(orderOf(0, list), ["A", "B", "N"]);
  assert.deepEqual(orderOf(1, list), ["N", "B", "A"]);
  assert.deepEqual(list, ["A", "B", "N"]);
});

test("wallRounds: warm-up runs, then one time per subject per round", () => {
  const calls = [];
  const run = (s) => {
    calls.push(s.name);
    return { A: 2, B: 3, N: 4 }[s.name];
  };
  const list = [{ name: "A" }, { name: "B" }, { name: "N" }];
  const times = wallRounds(list, 3, 1, run);
  assert.deepEqual(calls, ["A", "B", "N", "A", "B", "N", "N", "B", "A", "A", "B", "N"]);
  assert.deepEqual(times, { A: [2, 2, 2], B: [3, 3, 3], N: [4, 4, 4] });
  assert.deepEqual(pairRatios(times, "B", "N"), [0.75, 0.75, 0.75]);
});

test("parseTime reads /usr/bin/time on macOS and Linux", () => {
  const mac = "        0.01 real         0.00 user         0.00 sys\n           5193728  maximum resident set size\n                 0  average shared memory size\n               547  page reclaims\n";
  assert.deepEqual(parseTime(mac, "darwin"), { rss: 5193728, reclaims: 547 });
  assert.deepEqual(parseTime("ep9-cold-time 5072 431\n", "linux"), { rss: 5072 * 1024, reclaims: 431 });
  assert.equal(parseTime("nothing", "linux"), null);
  assert.equal(parseTime("nothing", "darwin"), null);
});

test("runOnce: a subject must exit 0 with no stdout", (t) => {
  const f = fakes(t);
  assert.ok(runOnce(f.ok("A")) > 0);
  assert.throws(() => runOnce(f.bad("A")), /status 1/);
  assert.throws(() => runOnce(f.talks("A")), /stdout "hi\\n"/);
});

test("cold: a report from 3 fake engines", (t) => {
  const f = fakes(t);
  const list = [f.ok("A"), f.ok("B"), f.ok("N")];
  const deps = {
    subjects: list,
    equalBuilds: () => [],
    memory: (s) => ({ rss: { A: 100, B: 120, N: 300 }[s.name], reclaims: 7 }),
    instructions: (_, s) => ({ median: { A: 1000, B: 1500 }[s.name], note: "fake" }),
  };
  const text = cold({ rounds: 7, warmup: 1, rssRuns: 1, root: "." }, deps);
  const lines = text.trim().split("\n").map((l) => l.split("\t"));
  assert.deepEqual(lines[0], ["subject", "command", "wall_ms_median", "instructions", "peak_rss_bytes", "page_reclaims"]);
  assert.deepEqual(lines.slice(1, 4).map((l) => [l[0], l[3], l[4], l[5]]), [
    ["A", "1000", "100", "7"],
    ["B", "1500", "120", "7"],
    ["N", "-", "300", "7"],
  ]);
  assert.equal(lines[4][0], "ratio");
  assert.deepEqual(lines.slice(5, 7).map((l) => l[1]), ["B/N", "A/N"]);
  for (const l of lines.slice(5, 7)) {
    assert.ok(Number(l[2]) > 0, l.join(" "));
    // n = 7 has a 95% interval: ranks 1 and 7.
    assert.ok(Number(l[3]) <= Number(l[2]) && Number(l[2]) <= Number(l[4]), l.join(" "));
  }
  assert.deepEqual(lines[7], ["B-A", "instructions", "500"]);
});

test("report: unequal builds are VOID and print no ratio", () => {
  const list = [{ name: "A", cmd: "a", args: [] }, { name: "B", cmd: "b", args: [] }, { name: "N", cmd: "n", args: [] }];
  const times = { A: [1e6], B: [2e6], N: [3e6] };
  const text = report({ list, times, mem: {}, ins: {}, voidWhy: ["PROFILE: [profile.release] lto: false, root \"fat\""] });
  assert.match(text, /^VOID\tPROFILE: /m);
  assert.doesNotMatch(text, /ratio|B-A/);
  assert.match(text, /^B\tb\t2\.000\t-\t-\t-$/m);
});

test("equalBuilds holds on this tree (rt-guards LOCK and PROFILE)", () => {
  assert.deepEqual(equalBuilds(path.resolve(import.meta.dirname, "../../..")), []);
});
