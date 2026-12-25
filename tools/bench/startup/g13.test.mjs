// Tests of g13.mjs with fake engines: node --test tools/bench/startup/g13.test.mjs
// The fakes are scripts with a "#!" line, so the tests that start them do not run on Windows.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { PATHS, ROWS, UsageError, loadStats, parseArgs, parseRaw, pinnedRows, ratio, rowStart, rowTsc, rowUnit, treeOf, unitFaults } from "./g13.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const NEED = ["--ep9", "a", "--ep9c", "b", "--starts", "c", "--out", "d"];
const sha = (text) => createHash("sha256").update(text).digest("hex");

test("the arguments", () => {
  assert.deepEqual(parseArgs(NEED).rows, ROWS);
  assert.equal(parseArgs([...NEED, "--rounds", "20", "--cold", "25"]).cold, 25);
  for (const bad of [[], ["--ep9", "a"], [...NEED, "--rows", "x"], [...NEED, "--rounds", "19"], [...NEED, "--rounds", "2x"], [...NEED, "--more", "1"], [...NEED, "--host"], ["--ep9", "a", "--starts", "c", "--out", "d"]]) {
    assert.throws(() => parseArgs(bad), UsageError, bad.join(" "));
  }
});

test("the rows of STARTUP-SET are pinned, and node is the version of the row", () => {
  const rows = pinnedRows(readFileSync(path.join(ROOT, "expectations/startup-set.txt"), "utf8"));
  assert.deepEqual(Object.keys(rows).sort(), [...ROWS].sort());
  assert.match(rows["ep9-e-0"], /^node:24\.\d+\.\d+$/);
  assert.deepEqual(pinnedRows("# a pinned b\nx TBD -\ny  pinned  z\n"), { y: "z" });
});

test("the times of the timer", () => {
  assert.deepEqual(parseRaw("a\t1.5\t2\nb\t3\t4\n", ["a", "b"], 2), { a: [1.5, 2], b: [3, 4] });
  for (const bad of ["a\t1.5\n", "a\t1\t0\n", "a\t1\tx\n", ""]) assert.throws(() => parseRaw(bad, ["a"], 2), /no 2 times for a/);
});

test("the ratio: best against best, and the median of the rounds", () => {
  const q = ratio({ a: [10, 20, 30, 40, 50, 60], b: [10, 10, 10, 10, 10, 5] }, ["a", "b"]);
  assert.deepEqual([q.best, q.median, q.low, q.high], [2, 3.5, 1, 12]);
});

test("what a unit run must show", () => {
  const stats = (n, unit) => `load-stats: compiles ${n}\nload-stats: string-compiles 0\n${unit ? "load-stats: unit load a.ep9u\n" : ""}`;
  const of = (stderr, stdout = "x", status = 0) => ({ status, stdout, stderr });
  const [a, b] = [of(stats(1)), of(stats(0, true))];
  assert.deepEqual(loadStats(b.stderr), { compiles: 0, strings: 0, units: ["load a.ep9u"] });
  assert.deepEqual(unitFaults("x", a, b, "load"), []);
  assert.deepEqual(unitFaults("x", a, b, "native-n/a"), []);
  for (const [run, word] of [
    [["y", a, b, "load"], /the source run prints other text than node/],
    [["x", a, of(stats(0, true), "x", 1), "load"], /the unit run: status 1/],
    [["x", a, b, "error"], /ep9c inspect says error/],
    [["x", a, a, "load"], /the unit run: 1 compiles, 0 units/],
    [["x", b, b, "load"], /the source run: 0 compiles, 1 units/],
    [["x", a, of(stats(0, true).replace("string-compiles 0", "string-compiles 1")), "load"], /string compiles: 0 and 1/],
    [["x", of(""), b, "load"], /the source run: NaN compiles/],
  ]) assert.match(unitFaults(...run).join("; "), word);
});

test("the tree ids are those of HEAD", () => {
  const t = treeOf();
  assert.match(t.commit, /^[0-9a-f]{40}$/);
  assert.equal(typeof t.dirty, "boolean");
  assert.deepEqual(Object.keys(t.tree), PATHS);
});

// ---- the rows with fake engines ------------------------------------------------------------------

/** ep9 as a node script. FAKE_* of `env` in the text switch its faults on. */
const EP9 = (faults) => `#!${process.execPath}
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const faults = ${JSON.stringify(faults)};
let args = process.argv.slice(2);
const has = (w) => faults.includes(w);
if (args[0] === "-e") process.exit(has("e") ? 70 : 0);
if (args[0] === "run") {
  args.shift();
  const cache = args[0].startsWith("--code-cache=") && args[0].slice(13);
  if (args[0].startsWith("--")) {
    if (has("no-cache")) { console.error('ep9 run: unknown flag "' + args[0] + '"'); process.exit(2); }
    args.shift();
  }
  if (cache && has("bad-cache") && fs.existsSync(cache + "/entry")) process.exit(0);
  if (cache && !has("no-store")) fs.writeFileSync(cache + "/entry", "x");
} else {
  const unit = args.includes("--unit");
  if (args[0] === "--load-stats") {
    args.shift();
    console.error("load-stats: compiles " + (unit && !has("no-load") ? 0 : 1) + "\\nload-stats: string-compiles 0" + (unit ? "\\nload-stats: unit load a" : ""));
  }
  args = args.slice(-1);
}
const r = spawnSync(process.execPath, args, { encoding: "utf8" });
process.stdout.write(has("text") ? "other" : r.stdout);
process.exit(r.status);
`;
const EP9C = `#!${process.execPath}
const a = process.argv.slice(2);
if (a[0] === "build") require("node:fs").writeFileSync(a[4], "unit");
else console.log("outcome: load");
`;
/** The timer: \`rounds\` times for each case, the first case is the slowest. */
const STARTS = `#!${process.execPath}
const [file, rounds] = process.argv.slice(2);
require("node:fs").readFileSync(file, "utf8").trim().split("\\n").forEach((l, i) =>
  console.log([l.split("\\t")[0], ...Array(Number(rounds)).fill(10 / (i + 1))].join("\\t")));
`;
const TSC = `
const [out, , file] = process.argv.slice(3);
if (process.argv[2] === "-v") console.log("Version 6.0.3");
else { require("node:fs").mkdirSync(out); require("node:fs").writeFileSync(out + "/a.js", require("node:fs").readFileSync(file)); }
`;

function withEngines(faults, f) {
  const dir = mkdtempSync(path.join(os.tmpdir(), "ep9-g13-test-"));
  try {
    const o = { node: process.execPath, inputs: path.join(dir, "in"), rounds: 20, cold: 0 };
    for (const [name, text] of [["ep9", EP9(faults)], ["ep9c", EP9C], ["starts", STARTS]]) {
      o[name] = path.join(dir, name);
      writeFileSync(o[name], text, { mode: 0o755 });
    }
    const files = { "typescript-js-1-call/lib/typescript.js": "var ts = { ScriptTarget: {}, ModuleKind: {}, transpileModule: (t) => ({ outputText: t }) };\n", "tsc-small-project/lib/tsc.js": TSC, "tsc-small-project/project/a.ts": "let a = 1;\n" };
    for (const [name, text] of Object.entries(files)) {
      mkdirSync(path.dirname(path.join(o.inputs, name)), { recursive: true });
      writeFileSync(path.join(o.inputs, name), text);
    }
    const work = path.join(dir, "work");
    mkdirSync(work);
    f(o, work, files);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
const fakes = { skip: process.platform === "win32" && "the fake engines are scripts" };

test("row ep9-e-0", fakes, () => {
  withEngines([], (o, dir) => {
    const r = rowStart({ ...o, cold: 21 }, dir);
    assert.equal(r.state, "read");
    assert.deepEqual([Object.keys(r.times), r.times.ep9.length, r.cold.ep9.length], [["node", "ep9"], 20, 21]);
    // node is a copy: the program that runs this script would stay in memory in the cold rounds.
    assert.equal(readFileSync(path.join(dir, "cases.txt"), "utf8").split("\n")[0].split("\t")[3], path.join(dir, path.basename(o.node)));
  });
  withEngines(["e"], (o, dir) => assert.match(rowStart(o, dir).why.join(), /^ep9 -e 0: status 70/));
});

test("row typescript-js-1-call", fakes, () => {
  const source = (files) => `npm:x,lib/typescript.js:sha256:${sha(files["typescript-js-1-call/lib/typescript.js"])}`;
  withEngines([], (o, dir, files) => {
    const r = rowUnit(o, dir, source(files));
    assert.deepEqual([r.state, r.why, Object.keys(r.times)], ["read", [], ["source", "unit", "node", "node-cached"]]);
    assert.throws(() => rowUnit(o, dir, "npm:x,lib/typescript.js:sha256:0"), /is not the file of the row/);
  });
  withEngines(["no-load"], (o, dir, files) => assert.match(rowUnit(o, dir, source(files)).why.join(), /the unit run: 1 compiles/));
  withEngines(["text"], (o, dir, files) => assert.equal(rowUnit(o, dir, source(files)).state, "fails"));
});

test("row tsc/small-project", fakes, () => {
  const source = (files) => `npm:x,hint-hono:src/a.ts:sha256:${sha(files["tsc-small-project/project/a.ts"])}`;
  withEngines([], (o, dir, files) => {
    const r = rowTsc(o, dir, source(files));
    assert.deepEqual([r.state, r.why, Object.keys(r.times)], ["read", [], ["cold", "warm", "cold-v", "warm-v", "node-v"]]);
  });
  // An ep9 with no switch of a code cache, and one that stores nothing.
  for (const [fault, word] of [["no-cache", /run --no-code-cache: status 2: ep9 run: unknown flag/], ["no-store", /the cache folder is empty/]]) {
    withEngines([fault], (o, dir, files) => {
      const r = rowTsc(o, dir, source(files));
      assert.equal(r.state, "not built");
      assert.match(r.why.join("; "), word);
      assert.equal(r.times, undefined);
    });
  }
  // A run from the cache that ends with status 0 and writes nothing.
  withEngines(["bad-cache"], (o, dir, files) => {
    const r = rowTsc(o, dir, source(files));
    assert.deepEqual([r.state, r.times], ["fails", undefined]);
    assert.match(r.why.join("; "), /\(cache: on\): status 0, other files than node/);
  });
});
