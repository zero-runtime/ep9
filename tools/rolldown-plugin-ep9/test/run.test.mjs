// node --test --test-force-exit --test-timeout=180000 tools/rolldown-plugin-ep9/test/run.test.mjs
// T3 of rolldown-plugin-ep9 (README "Tests"): the pinned app of test/app, built as in T2, runs on
// `ep9 run --unit-dir` from the units of the plugin: node's output and no compile of a file. Run it
// through bash scripts/rolldown-plugin-test.sh, which sets EP9C and EP9_ROLLDOWN (as for T2) and
//   EP9   the ep9 binary of this tree: the same commit and target as EP9C, so the same build id
// Guards: the file 180 s (fileGuard); the Rolldown import 60 s; each test 120 s; each Rolldown
// build 90 s; each ep9 child 60 s. Case folders: target/tmp/rolldown-plugin-ep9/.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { after, test } from "node:test";
import { pathToFileURL } from "node:url";

import ep9Units from "../index.mjs";
import { runProcess } from "../lib/run.mjs";
import { caseDir, fileGuard, removeCaseDirs, ROOT, withTimeout } from "./helpers.mjs";

fileGuard(180000, "T3 run.test.mjs");
after(removeCaseDirs);

const T = { timeout: 120000 };
const CHILD_MS = 60000;
const APP = path.join(ROOT, "tools", "rolldown-plugin-ep9", "test", "app");
const EXPECTED = JSON.parse(fs.readFileSync(path.join(APP, "expected.json"), "utf8"));
const { EP9, EP9C, EP9_ROLLDOWN } = process.env;
if (!EP9 || !EP9C || !EP9_ROLLDOWN) {
  throw new Error("run.test: EP9, EP9C and EP9_ROLLDOWN are not all set (run bash scripts/rolldown-plugin-test.sh)");
}
const { rolldown } = await withTimeout(
  import(pathToFileURL(path.join(EP9_ROLLDOWN, "node_modules", "rolldown", "dist", "index.mjs")).href),
  60000,
  "the Rolldown import",
);

/**
 * Builds the app (or the entries `input` of the folder `cwd`) with the plugin into a new case folder;
 * gives the build directory.
 */
async function build({ cwd = APP, input = EXPECTED.input, baseline = false, facts } = {}) {
  const dist = path.join(caseDir(), "dist");
  const run = async () => {
    const bundle = await rolldown({
      cwd,
      input,
      plugins: [ep9Units({ ep9c: EP9C, timeoutMs: CHILD_MS, baseline, facts })],
    });
    try {
      await bundle.write({
        dir: dist,
        format: "es",
        entryFileNames: "[name].js",
        chunkFileNames: "chunks/[name].js",
      });
    } finally {
      await bundle.close();
    }
  };
  await withTimeout(run(), 90000, "rolldown build");
  return dist;
}

/**
 * `ep9 run --load-stats --unit-dir <dist>/.ep9u <dist>/<entry>`: asserts node's output and exit 0;
 * gives the last compile count, the `unit` stats lines (each once, sorted) and the warnings.
 */
async function runFromUnits(dist, entry) {
  const args = ["run", "--load-stats", "--unit-dir", path.join(dist, ".ep9u"), path.join(dist, entry)];
  const r = await runProcess(EP9, args, { cwd: dist, timeoutMs: CHILD_MS });
  assert.equal(r.code, 0, `${entry}: ${r.stderr}`);
  assert.deepEqual(r.stdout.split(/\r?\n/).filter((l) => l !== ""), EXPECTED.node[entry], entry);
  const lines = r.stderr.split(/\r?\n/);
  const stats = (key) => lines.filter((l) => l.startsWith(`load-stats: ${key} `)).map((l) => l.slice(`load-stats: ${key} `.length));
  return {
    compiles: stats("compiles").at(-1),
    units: [...new Set(stats("unit"))].sort(),
    warnings: lines.filter((l) => l.startsWith("warning: ")),
  };
}

test("ep9_run_takes_every_chunk_from_its_unit", T, async () => {
  const dist = await build();
  assert.deepEqual(await runFromUnits(dist, "main.js"), {
    compiles: "0",
    units: ["load chunks/lazy.js", "load chunks/shared.js", "load main.js"],
    warnings: [],
  });
  assert.deepEqual(await runFromUnits(dist, "worker.js"), {
    compiles: "0",
    units: ["load chunks/shared.js", "load worker.js"],
    warnings: [],
  });
});

test("a_chunk_that_changed_after_the_build_gives_one_warning", T, async () => {
  const dist = await build();
  fs.appendFileSync(path.join(dist, "chunks", "shared.js"), "\n// changed after the build\n");
  const got = await runFromUnits(dist, "main.js");
  assert.deepEqual(got.units, ["load chunks/lazy.js", "load main.js", "stale chunks/shared.js"]);
  assert.equal(got.warnings.length, 1, got.warnings.join("\n"));
  assert.match(got.warnings[0], /^warning: chunks\/shared\.js: bytecode unit not used \(stale: .*\); compiled from its text$/);
  assert.notEqual(got.compiles, "0");
});

/** Two chunks: each has a function with a loop, which runs its native code from its first call. */
const HOT = {
  "main.js": `import { sum } from "./shared.js";
class Point { constructor(x) { this.x = x; } get twice() { return this.x * 2; } }
function points(n) { let t = 0; for (let i = 0; i < n; i++) t += new Point(i).twice; return t; }
const late = await import("./late.js");
console.log(sum(1000), points(100), late.deep(3));
`,
  "shared.js": "export function sum(n) { let s = 0; for (let i = 0; i < n; i++) s += i / 2; return s; }\n",
  "late.js": `import { sum } from "./shared.js";
export function deep(n) { for (;;) { if (n === 0) try { throw new Error("late " + sum(4)); } catch (e) { return e.message; } n--; } }
`,
};

test("native_code_of_the_chunks_runs_with_no_jit", T, async () => {
  const cwd = caseDir();
  for (const [name, text] of Object.entries(HOT)) fs.writeFileSync(path.join(cwd, name), text);
  const dist = await build({ cwd, input: { main: "main.js" }, baseline: true });
  const runIn = async (dist, flags) => {
    const args = ["run", ...flags, "--load-stats", "--unit-dir", path.join(dist, ".ep9u"), path.join(dist, "main.js")];
    const r = await runProcess(EP9, args, { cwd: dist, timeoutMs: CHILD_MS });
    assert.equal(r.code, 0, r.stderr);
    assert.equal(r.stdout.trim(), "249750 9900 late 3");
    assert.match(r.stderr, /^load-stats: compiles 0$/m);
    const native = r.stderr.split(/\r?\n/).filter((l) => l.startsWith("load-stats: native-functions "));
    return Number(native.at(-1)?.split(" ").at(-1) ?? 0);
  };
  const run = (...flags) => runIn(dist, flags);
  assert.ok((await run("--jitless")) >= 3, "sum, points and deep");
  // The same with the facts of a run of the chunks: only what ran often has native code.
  const facts = path.join(cwd, "app.facts");
  const train = await runProcess(EP9, ["run", "--facts-out", facts, path.join(dist, "main.js")], { cwd: dist, timeoutMs: CHILD_MS });
  assert.equal(train.code, 0, train.stderr);
  const chosen = await build({ cwd, input: { main: "main.js" }, baseline: true, facts });
  assert.ok((await runIn(chosen, ["--jitless"])) >= 2, "sum and points");
  // The preset of the build: an ep9 with a JIT runs the bytecode of the same units.
  const jit = await runProcess(EP9, ["run", "--tier-report", "--tier=baseline", "-e", "0"], { cwd: dist, timeoutMs: CHILD_MS });
  if (jit.code === 0) assert.equal(await run(), 0);
});
