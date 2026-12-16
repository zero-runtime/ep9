// node --test --test-force-exit --test-timeout=180000 tools/rolldown-plugin-ep9/test/e2e.test.mjs
// T2 of rolldown-plugin-ep9 (README "Tests"): the pinned app of test/app (4 chunks) built by the
// pinned Rolldown with the plugin and the real ep9c; ep9c inspect reads each unit. Run it through
// bash scripts/rolldown-plugin-test.sh, which sets
//   EP9C          the ep9c binary of this tree (built by the script, debug or release)
//   EP9_ROLLDOWN  third_party/rolldown-npm (bash scripts/sync-rolldown.sh; no fetch here)
// Guards: the file 180 s (fileGuard); the Rolldown import 60 s; each test 120 s; each Rolldown
// build 90 s (withTimeout); each ep9c and node child 60 s. Case folders: target/tmp/rolldown-plugin-ep9/.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { after, test } from "node:test";
import { pathToFileURL } from "node:url";

import ep9Units from "../index.mjs";
import { runProcess } from "../lib/run.mjs";
import { caseDir, fileGuard, removeCaseDirs, ROOT, sha256, tree, withTimeout } from "./helpers.mjs";

fileGuard(180000, "T2 e2e.test.mjs");
after(removeCaseDirs);

const T = { timeout: 120000 };
const CHILD_MS = 60000;
const APP = path.join(ROOT, "tools", "rolldown-plugin-ep9", "test", "app");
const EXPECTED = JSON.parse(fs.readFileSync(path.join(APP, "expected.json"), "utf8"));
const EP9C = process.env.EP9C;
if (!EP9C) throw new Error("e2e: EP9C is not set (run bash scripts/rolldown-plugin-test.sh)");
const ROLLDOWN_PKG = path.join(process.env.EP9_ROLLDOWN || path.join(ROOT, "third_party", "rolldown-npm"), "node_modules", "rolldown");
const { rolldown, VERSION } = await withTimeout(
  import(pathToFileURL(path.join(ROLLDOWN_PKG, "dist", "index.mjs")).href),
  60000,
  "the Rolldown import",
);

// The 2 warning lines of `ep9c build` (crates/ep9c/src/lib.rs, `warning`): the only warnings a
// build may give. A clean checkout (a VM lane, CI) gives none.
const EP9C_WARNINGS = [
  "ep9c: warning: this ep9c was built from a tree with uncommitted engine changes",
  "ep9c: warning: the engine build id of this ep9c names no commit",
];

/**
 * Builds the app in `cwd` into `dist` (or `dir`, relative to `cwd`; `dir: null`: no dir and no
 * file, so Rolldown writes to <cwd>/dist) with the plugin. Returns Rolldown's output list. Fails
 * on any warning that is not an ep9c warning line.
 */
async function build(cwd, dist, { input = EXPECTED.input, sourcemap = false, dir = dist } = {}) {
  const warnings = [];
  const run = async () => {
    const bundle = await rolldown({
      cwd,
      input,
      logLevel: "warn",
      onLog(level, log) {
        if (level === "warn") warnings.push(String(log.message));
      },
      plugins: [ep9Units({ ep9c: EP9C, timeoutMs: CHILD_MS })],
    });
    try {
      const out = await bundle.write({
        ...(dir === null ? {} : { dir }),
        format: "es",
        entryFileNames: "[name].js",
        chunkFileNames: "chunks/[name].js",
        sourcemap,
      });
      return out.output;
    } finally {
      await bundle.close();
    }
  };
  const output = await withTimeout(run(), 90000, "rolldown build");
  for (const w of warnings) {
    assert.ok(
      EP9C_WARNINGS.some((x) => w.includes(x)),
      `a build warning that is not an ep9c warning line: ${w}`,
    );
  }
  return output;
}

const chunkNames = (output) =>
  output
    .filter((o) => o.type === "chunk")
    .map((o) => o.fileName)
    .sort();

/**
 * units.json of `dist`, and for each entry: the sha256 is the chunk's; ep9c inspect exits 0 with
 * no stderr, says load and loaded, a module unit, a source section that holds the chunk file
 * bytes, and 1 or more functions. `log`: a diagnostic line for each unit.
 */
async function checkUnits(dist, log = () => {}) {
  const index = JSON.parse(fs.readFileSync(path.join(dist, ".ep9u", "units.json"), "utf8"));
  assert.equal(index.format, "ep9-units");
  assert.equal(index.version, 1);
  assert.equal(index.root, "..");
  for (const u of index.units) {
    const chunk = fs.readFileSync(path.join(dist, ...u.file.split("/")));
    assert.equal(u.sha256, sha256(chunk), u.file);
    assert.equal(u.unit, `${u.file}.ep9u`);
    const unitPath = path.join(dist, ".ep9u", ...u.unit.split("/"));
    const unit = fs.readFileSync(unitPath);
    const r = await runProcess(EP9C, ["inspect", unitPath], { cwd: dist, timeoutMs: CHILD_MS });
    assert.equal(r.code, 0, `${u.file}: inspect exit ${r.code}: ${r.stderr}${r.stdout}`);
    assert.equal(r.stderr, "", u.file);
    const lines = r.stdout.split(/\r?\n/);
    if (lines.at(-1) === "") lines.pop();
    assert.equal(lines[1], "outcome: load", `${u.file}:\n${r.stdout}`);
    assert.equal(lines[2], "verdict: loaded", `${u.file}:\n${r.stdout}`);
    assert.ok(
      lines.some((l) => l.startsWith("source flags: module strict")),
      `${u.file}:\n${r.stdout}`,
    );
    const src = lines.map((l) => /^section source offset (\d+) size (\d+)$/.exec(l)).find(Boolean);
    assert.ok(src, `${u.file}: no source section:\n${r.stdout}`);
    const [offset, size] = [Number(src[1]), Number(src[2])];
    assert.equal(size, chunk.length, u.file);
    assert.ok(unit.subarray(offset, offset + size).equals(chunk), `${u.file}: the source section is the chunk file`);
    const fn = /^functions: (\d+)$/.exec(lines.at(-1));
    assert.ok(fn && Number(fn[1]) >= 1, `${u.file}: ${lines.at(-1)}`);
    log(`unit ${u.unit} ${unit.length} B, functions ${fn[1]}, chunk ${chunk.length} B sha256 ${u.sha256}`);
  }
  return index;
}

/** The path of a tree() line. */
const linePath = (l) => (l.endsWith("/") ? l.slice(0, -1) : l.split(" ")[0]);

test("the_pinned_app_builds_to_its_golden_chunks", T, async (t) => {
  assert.equal(VERSION, EXPECTED.rolldown);
  const pkg = JSON.parse(fs.readFileSync(path.join(ROLLDOWN_PKG, "package.json"), "utf8"));
  assert.equal(pkg.version, EXPECTED.rolldown);
  for (const [name, h] of Object.entries(EXPECTED.app)) {
    assert.equal(sha256(fs.readFileSync(path.join(APP, name))), h, `the app file ${name}`);
  }
  const dist = path.join(caseDir(), "dist");
  const output = await build(APP, dist);
  // Every value first (the log keeps them when a check below fails), then the checks.
  const got = chunkNames(output).map((file) => {
    const bytes = fs.readFileSync(path.join(dist, ...file.split("/")));
    t.diagnostic(`E1 chunk ${file} ${bytes.length} ${sha256(bytes)}`);
    return { file, size: bytes.length, sha256: sha256(bytes) };
  });
  assert.deepEqual(
    got.map((c) => c.file),
    EXPECTED.chunks.map((c) => c.file),
  );
  assert.deepEqual(
    got,
    EXPECTED.chunks.map(({ file, size, sha256: h }) => ({ file, size, sha256: h })),
  );
});

test("each_chunk_has_a_unit_and_ep9c_inspect_reads_it", T, async (t) => {
  const dist = path.join(caseDir(), "dist");
  const output = await build(APP, dist);
  const index = await checkUnits(dist, (line) => t.diagnostic(`E2 ${line}`));
  assert.equal(index.units.length, 4);
  assert.deepEqual(
    index.units.map((u) => u.file),
    chunkNames(output),
  );
  assert.deepEqual(
    index.units.map(({ file, entry, imports, dynamicImports }) => ({ file, entry, imports, dynamicImports })),
    EXPECTED.chunks.map(({ file, entry, imports, dynamicImports }) => ({ file, entry, imports, dynamicImports })),
  );
});

test("two_builds_give_equal_units", T, async () => {
  const a = path.join(caseDir(), "dist");
  const b = path.join(caseDir(), "dist");
  await build(APP, a);
  await build(APP, b);
  const ta = tree(path.join(a, ".ep9u"));
  assert.equal(ta.filter((l) => l.includes(".ep9u ")).length, 4);
  assert.ok(ta.some((l) => l.startsWith("units.json ")));
  assert.deepEqual(tree(path.join(b, ".ep9u")), ta);
});

test("nothing_is_written_outside_the_build_directory", T, async () => {
  const root = caseDir();
  fs.writeFileSync(path.join(root, "keep.txt"), "keep\n");
  const dist = path.join(root, "dist");
  const before = tree(root);
  const appBefore = tree(APP);
  const output = await build(APP, dist);
  const after = tree(root);
  assert.deepEqual(
    before.filter((l) => !after.includes(l)),
    [],
    "nothing removed or changed",
  );
  const written = output.map((o) => o.fileName);
  for (const l of after.filter((x) => !before.includes(x))) {
    const p = linePath(l);
    assert.ok(!p.endsWith(".tmp"), l);
    assert.ok(!l.includes(" -> "), `a link: ${l}`);
    if (p === "dist") continue;
    assert.ok(p.startsWith("dist/"), `outside dist: ${l}`);
    const rel = p.slice("dist/".length);
    const byRolldown = written.includes(rel) || written.some((w) => w.startsWith(`${rel}/`));
    assert.ok(byRolldown || rel === ".ep9u" || rel.startsWith(".ep9u/"), `not by Rolldown and not in dist/.ep9u: ${l}`);
  }
  assert.deepEqual(tree(APP), appBefore, "the app folder does not change");
});

test("a_second_build_replaces_the_units", T, async () => {
  const root = caseDir();
  const app = path.join(root, "app");
  fs.mkdirSync(app);
  for (const name of Object.keys(EXPECTED.app)) fs.copyFileSync(path.join(APP, name), path.join(app, name));
  const dist = path.join(root, "dist");
  // A relative output dir: Rolldown and the plugin resolve it from the build's cwd (the app copy).
  await build(app, dist, { dir: "../dist" });
  const first = await checkUnits(dist);
  assert.deepEqual(
    first.units.map((u) => u.sha256),
    EXPECTED.chunks.map((c) => c.sha256),
  );
  const shared = fs.readFileSync(path.join(app, "shared.js"), "utf8");
  const changed = shared.replace("':'", "'='").replace("base = 40", "base = 50");
  assert.notEqual(changed, shared);
  fs.writeFileSync(path.join(app, "shared.js"), changed);
  await build(app, dist, { dir: "../dist" });
  const second = await checkUnits(dist);
  assert.deepEqual(
    second.units.map((u) => u.file),
    first.units.map((u) => u.file),
  );
  const moved = second.units.filter((u, i) => u.sha256 !== first.units[i].sha256).map((u) => u.file);
  assert.ok(moved.includes("chunks/shared.js") && moved.includes("main.js"), `changed chunks: ${moved}`);
  // Only the entry worker: the units of the chunks that are gone are gone (Rolldown may keep
  // their old files in dist; they get no unit and no entry).
  const output = await build(app, dist, { input: { worker: "worker.js" }, dir: "../dist" });
  const names = chunkNames(output);
  assert.ok(!names.includes("main.js"));
  const third = await checkUnits(dist);
  assert.deepEqual(
    third.units.map((u) => u.file),
    names,
  );
  const files = tree(path.join(dist, ".ep9u"))
    .filter((l) => !l.endsWith("/"))
    .map(linePath)
    .sort();
  assert.deepEqual(files, [...names.map((n) => `${n}.ep9u`), "units.json", ".ep9-units"].sort());
  // No dir and no file: Rolldown writes to <cwd>/dist (here the app copy) and the plugin makes
  // the units there.
  const own = path.join(app, "dist");
  const out4 = await build(app, own, { dir: null });
  const index4 = await checkUnits(own);
  assert.deepEqual(
    index4.units.map((u) => u.file),
    chunkNames(out4),
  );
  assert.equal(index4.units.length, 4);
});

test("with_sourcemap_the_unit_holds_the_file_text", T, async () => {
  const dist = path.join(caseDir(), "dist");
  const output = await build(APP, dist, { sourcemap: true });
  const maps = output.filter((o) => o.type === "asset" && o.fileName.endsWith(".map")).map((o) => o.fileName);
  assert.equal(maps.length, 4, `maps: ${maps}`);
  const index = await checkUnits(dist);
  assert.deepEqual(
    index.units.map((u) => u.file),
    EXPECTED.chunks.map((c) => c.file),
  );
  for (const m of maps) assert.ok(!fs.existsSync(path.join(dist, ".ep9u", ...`${m}.ep9u`.split("/"))), m);
  for (const u of index.units) {
    const text = fs.readFileSync(path.join(dist, ...u.file.split("/")), "utf8");
    assert.ok(text.includes("//# sourceMappingURL="), `${u.file} names its map`);
  }
});

test("the_built_app_prints_its_output_on_node", T, async () => {
  const dist = path.join(caseDir(), "dist");
  await build(APP, dist);
  for (const [file, want] of Object.entries(EXPECTED.node)) {
    const r = await runProcess(process.execPath, [path.join(dist, file)], { cwd: dist, timeoutMs: CHILD_MS });
    assert.equal(r.code, 0, `${file}: ${r.stderr}`);
    assert.deepEqual(r.stdout.split(/\r?\n/).filter((l) => l !== ""), want, file);
  }
});
