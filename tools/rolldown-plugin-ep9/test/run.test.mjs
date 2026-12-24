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

/** Builds the app with the plugin into a new case folder; gives the build directory. */
async function build() {
  const dist = path.join(caseDir(), "dist");
  const run = async () => {
    const bundle = await rolldown({
      cwd: APP,
      input: EXPECTED.input,
      plugins: [ep9Units({ ep9c: EP9C, timeoutMs: CHILD_MS })],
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
