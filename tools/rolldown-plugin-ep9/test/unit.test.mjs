// node --test --test-force-exit --test-timeout=60000 tools/rolldown-plugin-ep9/test/unit.test.mjs
// T1 of rolldown-plugin-ep9 (README "Tests"): the plugin logic with a fake runner in place of
// ep9c, a hand-made outputOptions, bundle and plugin context. No Rolldown, no ep9c, no network,
// no cargo: it runs on any host with node. Case folders: target/tmp/rolldown-plugin-ep9/.
// Guards: each test 30 s; the file 60 s (fileGuard).
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { after, test } from "node:test";
import { pathToFileURL } from "node:url";

import ep9Units from "../index.mjs";
import { findProgram, MAX_OUTPUT, programPath, runProcess } from "../lib/run.mjs";
import { buildDir, checkOptions, makeUnits, unitsJsonText } from "../lib/units.mjs";
import { caseDir, fileGuard, removeCaseDirs, ROOT, sha256, tree, withTimeout } from "./helpers.mjs";

fileGuard(60000, "T1 unit.test.mjs");
after(removeCaseDirs);

const T = { timeout: 30000 };
const ES = (dir) => ({ format: "es", dir });

/** A plugin context: warn records, error throws (as Rolldown's this.error). */
function context() {
  const warnings = [];
  return {
    warnings,
    warn(m) {
      warnings.push(typeof m === "string" ? m : m.message);
    },
    error(m) {
      throw new Error(typeof m === "string" ? m : m.message);
    },
  };
}

/**
 * The chunk files on disk in <case>/dist and their bundle entries. `files`: name -> { code,
 * isEntry, imports, dynamicImports }. `assets`: names of asset files. `reverse`: the bundle keys
 * in the other order.
 */
function makeBuild(files, { assets = [], reverse = false, root = caseDir() } = {}) {
  const dir = path.join(root, "dist");
  fs.mkdirSync(dir, { recursive: true });
  const entries = [];
  for (const [name, spec] of Object.entries(files)) {
    const code = spec.code ?? `export const v = ${JSON.stringify(name)};\n`;
    const abs = path.join(dir, ...name.split("/"));
    fs.mkdirSync(path.dirname(abs), { recursive: true });
    fs.writeFileSync(abs, code);
    entries.push([
      name,
      {
        type: "chunk",
        fileName: name,
        code,
        isEntry: spec.isEntry ?? false,
        imports: spec.imports ?? [],
        dynamicImports: spec.dynamicImports ?? [],
      },
    ]);
  }
  for (const name of assets) {
    const abs = path.join(dir, ...name.split("/"));
    fs.mkdirSync(path.dirname(abs), { recursive: true });
    fs.writeFileSync(abs, "{}\n");
    entries.push([name, { type: "asset", fileName: name, source: "{}\n" }]);
  }
  if (reverse) entries.reverse();
  return { root, dir, bundle: Object.fromEntries(entries) };
}

/**
 * A fake ep9c: reads the input (args[2]) and writes the -o file (args[5]) in cwd, as ep9c does.
 * `fail`: name -> { code, stderr }; `stderr`: name -> text of a good run; `onCall`: a hook.
 */
function fakeRunner({ fail = {}, stderr = {}, onCall, delayMs = 5 } = {}) {
  const state = { calls: [], open: 0, maxOpen: 0 };
  state.run = async function run(bin, args, opts) {
    state.calls.push({ bin, args: [...args], opts: { ...opts }, argc: arguments.length });
    state.open += 1;
    state.maxOpen = Math.max(state.maxOpen, state.open);
    try {
      await new Promise((r) => setTimeout(r, delayMs));
      const name = args[2].slice(2);
      if (onCall) await onCall({ bin, args, opts, name });
      if (fail[name]) return { code: fail[name].code, stdout: "", stderr: fail[name].stderr };
      const text = fs.readFileSync(path.join(opts.cwd, args[2]));
      fs.writeFileSync(path.join(opts.cwd, args[5]), Buffer.concat([Buffer.from("FAKEUNIT\n"), text]));
      return { code: 0, stdout: "", stderr: stderr[name] ?? "" };
    } finally {
      state.open -= 1;
    }
  };
  return state;
}

const OPTS = checkOptions({ ep9c: "fake-ep9c", jobs: 2 });
const OUTSIDE = (tr) => tr.filter((l) => !l.startsWith(".ep9u"));
/** The owner mark that the plugin writes in a unit folder it makes, before any unit. */
const MARK = ".ep9-units";

test("one_unit_for_each_chunk_and_none_for_an_asset", T, async () => {
  const plugin = ep9Units({ ep9c: "fake-ep9c" });
  assert.equal(plugin.name, "ep9-units");
  assert.equal(plugin.writeBundle.order, "post");
  assert.equal(plugin.writeBundle.sequential, true);
  assert.equal(typeof plugin.writeBundle.handler, "function");
  const b = makeBuild(
    { "main.js": { isEntry: true }, "chunks/b.js": {}, "c.js": {} },
    { assets: ["main.js.map", "assets/logo.svg"] },
  );
  const f = fakeRunner();
  const ctx = context();
  const index = await makeUnits(ctx, ES(b.dir), b.bundle, OPTS, f.run);
  assert.equal(f.calls.length, 3);
  const files = ["c.js", "chunks/b.js", "main.js"];
  for (const name of files) {
    const call = f.calls.find((c) => c.args[2] === `./${name}`);
    assert.ok(call, name);
    assert.equal(call.bin, "fake-ep9c");
    assert.deepEqual(call.args, ["build", "--bytecode", `./${name}`, "--module", "-o", `./.ep9u/${name}.ep9u`]);
    assert.equal(call.opts.cwd, b.dir);
    assert.ok(fs.statSync(path.join(b.dir, ".ep9u", ...`${name}.ep9u`.split("/"))).size > 0);
  }
  assert.deepEqual(
    index.units.map((u) => u.unit),
    files.map((n) => `${n}.ep9u`),
  );
  assert.deepEqual(ctx.warnings, []);
  assert.ok(!fs.existsSync(path.join(b.dir, ".ep9u", "main.js.map.ep9u")));
});

test("baseline_asks_for_native_code", T, async () => {
  const b = makeBuild({ "main.js": { isEntry: true } });
  const r = fakeRunner();
  await makeUnits(context(), ES(b.dir), b.bundle, checkOptions({ ep9c: "fake-ep9c", baseline: true }), r.run);
  assert.deepEqual(
    r.calls.map((c) => c.args),
    [["build", "--baseline", "./main.js", "--module", "-o", "./.ep9u/main.js.ep9u"]],
  );
});

test("the_facts_of_a_run_go_to_ep9c", T, async () => {
  const b = makeBuild({ "main.js": { isEntry: true } });
  const r = fakeRunner();
  const opts = checkOptions({ ep9c: "fake-ep9c", baseline: true, facts: "app.facts" }, {}, b.dir);
  await makeUnits(context(), ES(b.dir), b.bundle, opts, r.run);
  assert.deepEqual(r.calls[0].args.slice(-2), ["--facts", path.join(b.dir, "app.facts")]);
});

test("units_json_is_sorted_and_stable", T, async () => {
  // The import lists are not in code-unit order: units.json keeps Rolldown's order.
  const files = {
    "main.js": {
      isEntry: true,
      imports: ["chunks/s.js", "node:fs", "chunks/l.js", "/abs/ext.js"],
      dynamicImports: ["chunks/z.js", "https://x/y.js", "chunks/l.js"],
    },
    "chunks/s.js": {},
    "chunks/l.js": { imports: ["chunks/s.js"] },
    "chunks/z.js": {},
  };
  const a = makeBuild(files);
  const b = makeBuild(files, { reverse: true });
  assert.notDeepEqual(Object.keys(a.bundle), Object.keys(b.bundle));
  await makeUnits(context(), ES(a.dir), a.bundle, OPTS, fakeRunner().run);
  await makeUnits(context(), ES(b.dir), b.bundle, OPTS, fakeRunner().run);
  const ta = fs.readFileSync(path.join(a.dir, ".ep9u", "units.json"), "utf8");
  const tb = fs.readFileSync(path.join(b.dir, ".ep9u", "units.json"), "utf8");
  assert.equal(ta, tb);
  assert.ok(ta.endsWith("}\n") && !ta.endsWith("\n\n"));
  assert.ok(!ta.includes(a.root) && !ta.includes(ROOT), "no absolute path");
  const index = JSON.parse(ta);
  assert.deepEqual(Object.keys(index), ["format", "version", "goal", "root", "units"]);
  assert.equal(index.format, "ep9-units");
  assert.equal(index.version, 1);
  assert.equal(index.goal, "module");
  assert.equal(index.root, "..");
  assert.deepEqual(
    index.units.map((u) => u.file),
    ["chunks/l.js", "chunks/s.js", "chunks/z.js", "main.js"],
  );
  for (const u of index.units) {
    assert.deepEqual(Object.keys(u), ["file", "unit", "sha256", "entry", "imports", "dynamicImports"]);
    assert.equal(u.unit, `${u.file}.ep9u`);
    assert.equal(u.sha256, sha256(fs.readFileSync(path.join(a.dir, ...u.file.split("/")))));
  }
  const main = index.units[3];
  assert.equal(main.entry, true);
  assert.deepEqual(main.imports, ["chunks/s.js", "chunks/l.js"]);
  assert.deepEqual(main.dynamicImports, ["chunks/z.js", "chunks/l.js"]);
  assert.equal(index.units[0].entry, false);
  assert.equal(ta, `${JSON.stringify(index, null, 2)}\n`);
  // A nested unit folder: root goes up each part.
  assert.equal(JSON.parse(unitsJsonText([], checkOptions({ unitDir: "a/b" }, {}))).root, "../..");
});

test("nested_and_same_stem_chunks_get_their_own_units", T, async () => {
  const b = makeBuild({ "a.js": {}, "a.mjs": {}, "chunks/a.js": {} });
  const f = fakeRunner();
  await makeUnits(context(), ES(b.dir), b.bundle, OPTS, f.run);
  assert.deepEqual(f.calls.map((c) => c.args[5]).sort(), ["./.ep9u/a.js.ep9u", "./.ep9u/a.mjs.ep9u", "./.ep9u/chunks/a.js.ep9u"]);
  const units = tree(path.join(b.dir, ".ep9u")).filter((l) => l.includes(".ep9u "));
  assert.equal(units.length, 3);
  // Each unit holds its own chunk.
  for (const name of ["a.js", "a.mjs", "chunks/a.js"]) {
    const unit = fs.readFileSync(path.join(b.dir, ".ep9u", ...`${name}.ep9u`.split("/")), "utf8");
    assert.ok(unit.endsWith(`export const v = ${JSON.stringify(name)};\n`), name);
  }
  // A unit name that is the folder of another unit (a.js -> a.js.ep9u; a.js.ep9u/b.js ->
  // a.js.ep9u/b.js.ep9u), also when only the case differs, and a first folder units.json:
  // refused before any write, no process started.
  for (const [names, re] of [
    [["a.js", "a.js.ep9u/b.js"], /chunk "a\.js\.ep9u\/b\.js": its unit needs the folder \.ep9u\/a\.js\.ep9u, which is the unit of chunk "a\.js"/],
    [["a.js", "A.JS.EP9U/c/b.js"], /which is the unit of chunk "a\.js"/],
    [["units.json/x.js"], /chunk "units\.json\/x\.js": its unit needs the folder \.ep9u\/units\.json, which is the index file/],
  ]) {
    const c = makeBuild(Object.fromEntries(names.map((n) => [n, {}])));
    const before = tree(c.root);
    const g = fakeRunner();
    await assert.rejects(makeUnits(context(), ES(c.dir), c.bundle, OPTS, g.run), re, names.join(" "));
    assert.equal(g.calls.length, 0, names.join(" "));
    assert.deepEqual(tree(c.root), before, names.join(" "));
  }
  // A deeper units.json folder is no clash: only the first part names the index.
  const d = makeBuild({ "x/units.json/y.js": {} });
  await makeUnits(context(), ES(d.dir), d.bundle, OPTS, fakeRunner().run);
  assert.ok(fs.existsSync(path.join(d.dir, ".ep9u", "x", "units.json", "y.js.ep9u")));
});

test("a_name_outside_the_build_directory_is_refused", T, async () => {
  const bad = ["../x.js", "/abs.js", "a/../../x.js", "C:\\x.js", "a\\b.js", "a//b.js", ".ep9u/x.js", ".EP9U/x.js", "./a.js", "a/", ""];
  for (const name of bad) {
    const b = makeBuild({ "ok.js": {} });
    b.bundle[name] = { type: "chunk", fileName: name, code: "", isEntry: false, imports: [], dynamicImports: [] };
    const before = tree(b.root);
    const f = fakeRunner();
    await assert.rejects(makeUnits(context(), ES(b.dir), b.bundle, OPTS, f.run), /ep9-units: chunk .* no unit is made/, name);
    assert.equal(f.calls.length, 0, name);
    assert.deepEqual(tree(b.root), before, name);
  }
});

test("the_unit_dir_option_must_stay_inside", T, () => {
  for (const unitDir of ["", ".", "..", "../u", "/u", "a\\b", "a/", "a//b", "a/./b", "C:u", "C:\\u", 7]) {
    assert.throws(() => ep9Units({ unitDir }), /ep9-units: option unitDir/, String(unitDir));
    assert.throws(() => checkOptions({ unitDir }, {}), TypeError, String(unitDir));
  }
  assert.throws(() => ep9Units({ unitdir: "x" }), /unknown option "unitdir"/);
  assert.throws(() => ep9Units({ jobs: 0 }), /option jobs/);
  assert.throws(() => ep9Units({ jobs: 65 }), /option jobs/);
  assert.throws(() => ep9Units({ jobs: 1.5 }), /option jobs/);
  assert.throws(() => ep9Units({ timeoutMs: 1 }), /option timeoutMs/);
  assert.throws(() => ep9Units({ strict: "yes" }), /option strict/);
  assert.throws(() => ep9Units({ baseline: 1 }), /option baseline/);
  assert.throws(() => ep9Units({ baseline: true, facts: "" }), /option facts/);
  assert.throws(() => ep9Units({ facts: "app.facts" }), /option facts .* needs baseline/);
  assert.throws(() => ep9Units({ ep9c: "" }), /option ep9c/);
  assert.throws(() => ep9Units([]), /options must be an object/);
  const d = checkOptions(undefined, {});
  assert.equal(d.ep9c, "ep9c");
  assert.equal(d.unitDir, ".ep9u");
  assert.equal(d.strict, true);
  assert.equal(d.timeoutMs, 120000);
  assert.equal(d.baseline, false);
  assert.equal(d.facts, null);
  assert.ok(d.jobs >= 1 && d.jobs <= 4);
  assert.equal(checkOptions({}, { EP9C: "/opt/ep9c" }).ep9c, path.resolve("/opt/ep9c"));
  assert.equal(checkOptions({ ep9c: "x" }, { EP9C: "/opt/ep9c" }).ep9c, "x");
  assert.equal(checkOptions({ unitDir: "units/v1" }, {}).unitDir, "units/v1");
  // A relative ep9c path (option or EP9C) is made absolute from the folder of the call (the process
  // directory when the plugin is made), not from the build directory where ep9c runs. A bare
  // name stays a name (runProcess looks it up on PATH).
  const proj = caseDir();
  for (const [o, env, want] of [
    [{ ep9c: "./bin/ep9c" }, {}, path.join(proj, "bin", "ep9c")],
    [{ ep9c: "bin/ep9c" }, {}, path.join(proj, "bin", "ep9c")],
    [{}, { EP9C: "../x/ep9c" }, path.join(path.dirname(proj), "x", "ep9c")],
    [{ ep9c: "ep9c" }, {}, "ep9c"],
    [{}, { EP9C: "ep9c-dev" }, "ep9c-dev"],
  ]) {
    assert.equal(checkOptions(o, env, proj).ep9c, want, JSON.stringify([o, env]));
  }
  // The default folder is the process directory.
  assert.equal(checkOptions({ ep9c: "bin/ep9c" }, {}).ep9c, path.resolve("bin", "ep9c"));
});

test("an_old_unit_dir_is_replaced_and_a_link_is_refused", T, async (t) => {
  // An old unit folder of this plugin (it has its units.json): replaced.
  const b = makeBuild({ "a.js": {} });
  await makeUnits(context(), ES(b.dir), b.bundle, OPTS, fakeRunner().run);
  const old = path.join(b.dir, ".ep9u", "gone", "old.js.ep9u");
  fs.mkdirSync(path.dirname(old), { recursive: true });
  fs.writeFileSync(old, "old");
  await makeUnits(context(), ES(b.dir), b.bundle, OPTS, fakeRunner().run);
  assert.ok(!fs.existsSync(old));
  assert.deepEqual(
    fs.readdirSync(path.join(b.dir, ".ep9u")).sort(),
    [MARK, "a.js.ep9u", "units.json"],
  );
  // An empty folder at the unit folder name: used.
  const e0 = makeBuild({ "a.js": {} });
  fs.mkdirSync(path.join(e0.dir, ".ep9u"));
  await makeUnits(context(), ES(e0.dir), e0.bundle, OPTS, fakeRunner().run);
  assert.deepEqual(fs.readdirSync(path.join(e0.dir, ".ep9u")).sort(), [MARK, "a.js.ep9u", "units.json"]);
  // A folder that the plugin did not make (not empty; no units.json, or one of another format):
  // refused before any process starts; its files stay.
  for (const index of [null, '{"format":"other"}\n', "not json\n"]) {
    const u = makeBuild({ "a.js": {} });
    fs.mkdirSync(path.join(u.dir, "build"));
    fs.writeFileSync(path.join(u.dir, "build", "keep.txt"), "keep");
    if (index !== null) fs.writeFileSync(path.join(u.dir, "build", "units.json"), index);
    const before = tree(u.root);
    const g = fakeRunner();
    await assert.rejects(
      makeUnits(context(), ES(u.dir), u.bundle, checkOptions({ ep9c: "fake-ep9c", unitDir: "build" }, {}), g.run),
      /build is not empty and has no units\.json of this plugin/,
      String(index),
    );
    assert.equal(g.calls.length, 0);
    assert.deepEqual(tree(u.root), before, String(index));
  }
  // An asset in the unit folder (unitDir "assets" and Rolldown's default assetFileNames
  // assets/[name]-[hash][extname]), also when only the case differs: refused, the asset stays.
  for (const asset of ["assets/style-x.css", "Assets/logo.svg"]) {
    const v = makeBuild({ "a.js": {} }, { assets: [asset] });
    const before = tree(v.root);
    const g = fakeRunner();
    await assert.rejects(
      makeUnits(context(), ES(v.dir), v.bundle, checkOptions({ ep9c: "fake-ep9c", unitDir: "assets" }, {}), g.run),
      /asset ".*" is in the unit folder assets, which each build removes; set another unitDir/,
      asset,
    );
    assert.equal(g.calls.length, 0, asset);
    assert.deepEqual(tree(v.root), before, asset);
  }
  if (process.platform === "win32") {
    t.diagnostic("the link part is Unix only");
    return;
  }
  // .ep9u is a link to a folder outside the build directory: refused, the folder keeps its file.
  const c = makeBuild({ "a.js": {} });
  const outside = path.join(c.root, "outside");
  fs.mkdirSync(outside);
  fs.writeFileSync(path.join(outside, "keep.txt"), "keep");
  fs.symlinkSync(outside, path.join(c.dir, ".ep9u"));
  const f = fakeRunner();
  await assert.rejects(makeUnits(context(), ES(c.dir), c.bundle, OPTS, f.run), /is a link or not a folder/);
  assert.equal(f.calls.length, 0);
  assert.deepEqual(fs.readdirSync(outside), ["keep.txt"]);
  // A link on the way to a nested unit folder: refused too.
  const d = makeBuild({ "a.js": {} });
  fs.symlinkSync(outside, path.join(d.dir, "u"));
  await assert.rejects(makeUnits(context(), ES(d.dir), d.bundle, checkOptions({ unitDir: "u/v" }, {}), f.run), /is a link or not a folder/);
  assert.deepEqual(fs.readdirSync(outside), ["keep.txt"]);
  // A file at the unit folder name: refused, the file stays.
  const e = makeBuild({ "a.js": {} });
  fs.writeFileSync(path.join(e.dir, ".ep9u"), "file");
  await assert.rejects(makeUnits(context(), ES(e.dir), e.bundle, OPTS, f.run), /is a link or not a folder/);
  assert.equal(fs.readFileSync(path.join(e.dir, ".ep9u"), "utf8"), "file");
  assert.equal(f.calls.length, 0);
});

test("another_format_makes_no_unit_and_warns_once", T, async () => {
  for (const format of ["cjs", "iife", "umd"]) {
    const b = makeBuild({ "a.js": {} });
    const f = fakeRunner();
    const ctx = context();
    assert.equal(await makeUnits(ctx, { format, dir: b.dir }, b.bundle, OPTS, f.run), null);
    assert.equal(f.calls.length, 0);
    assert.deepEqual(ctx.warnings, [`ep9-units: format ${format}: no unit; only es output gets units`]);
    assert.ok(!fs.existsSync(path.join(b.dir, ".ep9u")));
  }
});

test("the_output_file_form_uses_its_folder", T, async () => {
  const b = makeBuild({ "main.js": { isEntry: true } });
  await makeUnits(context(), { format: "es", file: path.join(b.dir, "main.js") }, b.bundle, OPTS, fakeRunner().run);
  assert.deepEqual(fs.readdirSync(path.join(b.dir, ".ep9u")).sort(), [MARK, "main.js.ep9u", "units.json"]);
  // A relative dir or file is resolved from the build's cwd (Rolldown's cwd option), not from the
  // process directory.
  assert.equal(buildDir({ dir: "dist" }, b.root), b.dir);
  assert.equal(buildDir({ file: "dist/main.js" }, b.root), b.dir);
  assert.equal(buildDir({ dir: b.dir, file: "x/y.js" }, "/elsewhere"), b.dir);
  const c = makeBuild({ "main.js": {} });
  await makeUnits(context(), { format: "es", dir: "dist" }, c.bundle, OPTS, fakeRunner().run, c.root);
  assert.ok(fs.existsSync(path.join(c.dir, ".ep9u", "main.js.ep9u")));
  // No dir and no file: Rolldown writes to <cwd>/dist (its default) and gives writeBundle neither.
  assert.equal(buildDir({}, b.root), b.dir);
  const d = makeBuild({ "main.js": {} });
  await makeUnits(context(), { format: "es" }, d.bundle, OPTS, fakeRunner().run, d.root);
  assert.deepEqual(fs.readdirSync(path.join(d.dir, ".ep9u")).sort(), [MARK, "main.js.ep9u", "units.json"]);
  // A chunk that is not a file in the build directory (the folder is not where Rolldown wrote):
  // an error before anything is removed or written; no process starts.
  const e = makeBuild({ "main.js": {} });
  fs.mkdirSync(path.join(e.root, "elsewhere", ".ep9u"), { recursive: true });
  fs.writeFileSync(path.join(e.root, "elsewhere", ".ep9u", "units.json"), '{"format":"ep9-units"}\n');
  const before = tree(e.root);
  const g = fakeRunner();
  await assert.rejects(
    makeUnits(context(), { format: "es", dir: "elsewhere" }, e.bundle, OPTS, g.run, e.root),
    /chunk "main\.js" is not a file in the build directory .*elsewhere; no unit is made/,
  );
  assert.equal(g.calls.length, 0);
  assert.deepEqual(tree(e.root), before);
});

test("an_ep9c_failure_fails_the_build_and_names_the_chunk", T, async () => {
  const b = makeBuild({ "a.js": {}, "b.js": {}, "c.js": {} });
  const f = fakeRunner({ fail: { "b.js": { code: 1, stderr: "./b.js:1:5: SyntaxError: Unexpected token\n" } } });
  await assert.rejects(
    makeUnits(context(), ES(b.dir), b.bundle, OPTS, f.run),
    (e) => {
      assert.match(e.message, /no unit for 1 of 3 chunks; the first, b\.js: ep9c exit 1: \.\/b\.js:1:5: SyntaxError: Unexpected token/);
      return true;
    },
  );
  assert.equal(f.calls.length, 3);
  assert.ok(!fs.existsSync(path.join(b.dir, ".ep9u")), "the unit folder is removed (no units.json)");
  // A runner that rejects (ep9c does not start, or a time limit) is a failure too.
  const c = makeBuild({ "a.js": {} });
  const run = async () => {
    throw new Error("fake-ep9c cannot start: spawn fake-ep9c ENOENT");
  };
  await assert.rejects(makeUnits(context(), ES(c.dir), c.bundle, OPTS, run), /no unit for 1 of 1 chunks; the first, a\.js: fake-ep9c cannot start/);
  assert.ok(!fs.existsSync(path.join(c.dir, ".ep9u")));
  // Exit 0 with no unit file, or with an empty one: a failure too.
  for (const [what, write] of [
    ["no unit", () => {}],
    ["an empty unit", (cwd, out) => fs.writeFileSync(path.join(cwd, out), "")],
  ]) {
    const d = makeBuild({ "a.js": {} });
    const r0 = async (bin, args, { cwd }) => {
      write(cwd, args[5]);
      return { code: 0, stdout: "", stderr: "" };
    };
    await assert.rejects(
      makeUnits(context(), ES(d.dir), d.bundle, OPTS, r0),
      /no unit for 1 of 1 chunks; the first, a\.js: ep9c exit 0, but the unit file is not there or is empty/,
      what,
    );
    assert.ok(!fs.existsSync(path.join(d.dir, ".ep9u")), what);
  }
});

test("strict_false_warns_and_lists_no_unit", T, async () => {
  const b = makeBuild({ "a.js": {}, "b.js": {}, "c.js": {} });
  const f = fakeRunner({ fail: { "b.js": { code: 1, stderr: "./b.js:1:5: SyntaxError: x\n" } } });
  const ctx = context();
  const index = await makeUnits(ctx, ES(b.dir), b.bundle, checkOptions({ ep9c: "fake-ep9c", strict: false }, {}), f.run);
  assert.deepEqual(ctx.warnings, ["ep9-units: b.js: no unit: ep9c exit 1: ./b.js:1:5: SyntaxError: x"]);
  assert.deepEqual(
    index.units.map((u) => [u.file, u.unit]),
    [
      ["a.js", "a.js.ep9u"],
      ["b.js", null],
      ["c.js", "c.js.ep9u"],
    ],
  );
  assert.equal(index.units[1].sha256, sha256(fs.readFileSync(path.join(b.dir, "b.js"))));
  assert.deepEqual(fs.readdirSync(path.join(b.dir, ".ep9u")).sort(), [MARK, "a.js.ep9u", "c.js.ep9u", "units.json"]);
});

test("an_ep9c_warning_line_is_shown_once", T, async () => {
  const w = "ep9c: warning: this ep9c was built from a tree with uncommitted engine changes";
  const b = makeBuild({ "a.js": {}, "b.js": {}, "c.js": {} });
  const f = fakeRunner({ stderr: { "a.js": `${w}\n`, "b.js": `${w}\nanother line\n`, "c.js": `${w}\r\n` } });
  const ctx = context();
  await makeUnits(ctx, ES(b.dir), b.bundle, OPTS, f.run);
  assert.deepEqual(ctx.warnings, [w, "another line"]);
});

test("a_chunk_that_changes_while_ep9c_runs_is_an_error", T, async () => {
  const b = makeBuild({ "a.js": {}, "b.js": {} });
  const f = fakeRunner({
    onCall: ({ opts, name }) => {
      if (name === "a.js") fs.appendFileSync(path.join(opts.cwd, "a.js"), "// changed\n");
    },
  });
  await assert.rejects(makeUnits(context(), ES(b.dir), b.bundle, OPTS, f.run), /the first, a\.js: the chunk changed while ep9c ran/);
  assert.ok(!fs.existsSync(path.join(b.dir, ".ep9u")));
  // strict: false: a warning, "unit": null, and the unit that ep9c wrote from the old text is
  // removed (no unit of a chunk that changed stays).
  const c = makeBuild({ "a.js": {}, "b.js": {} });
  const g = fakeRunner({
    onCall: ({ opts, name }) => {
      if (name === "a.js") fs.appendFileSync(path.join(opts.cwd, "a.js"), "// changed\n");
    },
  });
  const ctx = context();
  const index = await makeUnits(ctx, ES(c.dir), c.bundle, checkOptions({ ep9c: "fake-ep9c", strict: false }, {}), g.run);
  assert.deepEqual(ctx.warnings, ["ep9-units: a.js: no unit: the chunk changed while ep9c ran"]);
  assert.deepEqual(
    index.units.map((u) => [u.file, u.unit]),
    [
      ["a.js", null],
      ["b.js", "b.js.ep9u"],
    ],
  );
  assert.deepEqual(fs.readdirSync(path.join(c.dir, ".ep9u")).sort(), [MARK, "b.js.ep9u", "units.json"]);
});

test("the_runner_stops_a_child_at_the_time_limit", T, async () => {
  const t0 = Date.now();
  await assert.rejects(
    withTimeout(runProcess(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { cwd: ROOT, timeoutMs: 500 }), 20000, "runProcess"),
    /ran longer than the time limit of 500 ms; stopped/,
  );
  assert.ok(Date.now() - t0 < 10000, `stopped after ${Date.now() - t0} ms`);
  // A normal exit gives its code and output; stdin is closed at once (an empty input).
  const r = await withTimeout(
    runProcess(
      process.execPath,
      ["-e", "process.stdin.resume(); let n = 0; process.stdin.on('data', (d) => { n += d.length; }); process.stdin.on('end', () => { process.stderr.write('in ' + n); process.exit(3); });"],
      { cwd: ROOT, timeoutMs: 20000 },
    ),
    30000,
    "runProcess",
  );
  assert.deepEqual(r, { code: 3, stdout: "", stderr: "in 0" });
  await assert.rejects(runProcess(path.join(ROOT, "no-such-ep9c"), [], { cwd: ROOT, timeoutMs: 5000 }), /cannot start/);
  // The output limit is MAX_OUTPUT (4 MiB), not node's default of 1 MiB: 2 MiB passes, 5 MiB stops.
  const write = (n) => ["-e", `process.stdout.write("x".repeat(${n}))`];
  const big = await withTimeout(runProcess(process.execPath, write(2 * 1024 * 1024), { cwd: ROOT, timeoutMs: 20000 }), 30000, "runProcess");
  assert.equal(big.code, 0);
  assert.equal(big.stdout.length, 2 * 1024 * 1024);
  assert.equal(MAX_OUTPUT, 4 * 1024 * 1024);
  await assert.rejects(
    withTimeout(runProcess(process.execPath, write(5 * 1024 * 1024), { cwd: ROOT, timeoutMs: 20000 }), 30000, "runProcess"),
    /wrote more than 4194304 bytes of output; stopped/,
  );
  // A bare name is looked up in the absolute folders of PATH only, never in the cwd of the run.
  const pdir = caseDir();
  const prog = (dir, mode) => {
    const p = path.join(dir, process.platform === "win32" ? "fake-prog.exe" : "fake-prog");
    fs.writeFileSync(p, "", { mode });
    return p;
  };
  const noExec = path.join(pdir, "noexec");
  const good = path.join(pdir, "good");
  const cwdDir = path.join(pdir, "cwd");
  for (const d of [noExec, good, cwdDir]) fs.mkdirSync(d);
  prog(noExec, 0o644);
  const want = prog(good, 0o755);
  prog(cwdDir, 0o755);
  const sep = process.platform === "win32" ? ";" : ":";
  // A relative entry that names a folder with the program (from the process directory): skipped.
  const rel = path.relative(process.cwd(), cwdDir);
  assert.ok(!path.isAbsolute(rel) && rel !== "", rel);
  const PATH = ["", ".", rel, ...(process.platform === "win32" ? [] : [noExec]), good].join(sep);
  assert.equal(findProgram("fake-prog", { PATH }), want);
  assert.equal(findProgram("fake-prog", { PATH: ["", ".", rel].join(sep) }), null);
  assert.equal(findProgram("fake-prog", {}), null);
  await assert.rejects(
    runProcess(`ep9c-no-such-${process.pid}`, [], { cwd: cwdDir, timeoutMs: 5000 }),
    /ep9c-no-such-\d+ cannot start: not found in the absolute folders of PATH/,
  );
  // A path with a separator is made absolute from the process directory, not from the cwd.
  assert.equal(programPath("./bin/ep9c", pdir), path.join(pdir, "bin", "ep9c"));
  assert.equal(programPath("ep9c", pdir), "ep9c");
  // The file guard of the tests (helpers.mjs) stops a file that hangs with a live handle.
  const helpers = pathToFileURL(path.join(ROOT, "tools", "rolldown-plugin-ep9", "test", "helpers.mjs")).href;
  const hang = `import { fileGuard } from ${JSON.stringify(helpers)}; fileGuard(500, "probe"); setInterval(() => {}, 1000); await new Promise(() => {});`;
  const t1 = Date.now();
  const gr = await withTimeout(
    runProcess(process.execPath, ["--input-type=module", "-e", hang], { cwd: ROOT, timeoutMs: 20000 }),
    30000,
    "fileGuard probe",
  );
  assert.deepEqual(gr, { code: 1, stdout: "", stderr: "probe: the test file ran longer than 500 ms; stopped\n" });
  assert.ok(Date.now() - t1 < 10000, `stopped after ${Date.now() - t1} ms`);
  // The guard never keeps a finished file alive.
  const t2 = Date.now();
  const done = await withTimeout(
    runProcess(process.execPath, ["--input-type=module", "-e", `import { fileGuard } from ${JSON.stringify(helpers)}; fileGuard(30000, "probe");`], {
      cwd: ROOT,
      timeoutMs: 20000,
    }),
    30000,
    "fileGuard probe",
  );
  assert.deepEqual(done, { code: 0, stdout: "", stderr: "" });
  assert.ok(Date.now() - t2 < 10000, `ended after ${Date.now() - t2} ms`);
});

test("kr2_only_chunk_files_reach_ep9c", T, async () => {
  const b = makeBuild({ "main.js": { isEntry: true }, "chunks/a.js": {}, "-dash.js": {} }, { assets: ["x.css"] });
  const chunks = new Set(Object.values(b.bundle).filter((o) => o.type === "chunk").map((o) => o.fileName));
  const before = OUTSIDE(tree(b.dir));
  const seen = [];
  const f = fakeRunner({
    onCall: ({ args, opts }) => {
      // Each path argument: "./" + a chunk name, a file in the build directory at the call.
      assert.equal(args.length, 6);
      assert.ok(args[2].startsWith("./") && chunks.has(args[2].slice(2)), args[2]);
      assert.ok(fs.statSync(path.join(opts.cwd, args[2])).isFile());
      assert.ok(args[5].startsWith("./.ep9u/") && args[5].endsWith(".ep9u"));
      assert.deepEqual(Object.keys(opts).sort(), ["cwd", "timeoutMs"], "no input text for the runner");
      seen.push(args[2]);
    },
  });
  await makeUnits(context(), ES(b.dir), b.bundle, OPTS, f.run);
  assert.deepEqual(seen.sort(), ["./-dash.js", "./chunks/a.js", "./main.js"]);
  for (const c of f.calls) assert.equal(c.argc, 3);
  assert.deepEqual(OUTSIDE(tree(b.dir)), before, "the files outside .ep9u do not change");
  // A relative ep9c path of the project folder reaches the runner as an absolute path (ep9c runs
  // with cwd = the build directory, so a relative one would name a file there).
  const g = fakeRunner();
  await makeUnits(context(), ES(b.dir), b.bundle, checkOptions({ ep9c: "./bin/ep9c", jobs: 2 }, {}, b.root), g.run);
  assert.equal(g.calls.length, 3);
  for (const c of g.calls) assert.equal(c.bin, path.join(b.root, "bin", "ep9c"));
});

test("jobs_bounds_the_processes_at_one_time", T, async () => {
  const files = Object.fromEntries(["a", "b", "c", "d", "e", "f"].map((n) => [`${n}.js`, {}]));
  for (const jobs of [1, 2]) {
    const b = makeBuild(files);
    const f = fakeRunner({ delayMs: 30 });
    const index = await makeUnits(context(), ES(b.dir), b.bundle, checkOptions({ ep9c: "fake-ep9c", jobs }, {}), f.run);
    assert.equal(f.calls.length, 6);
    assert.equal(f.maxOpen, jobs);
    assert.equal(index.units.length, 6);
  }
});

test("a_stopped_build_does_not_block_the_next_build", T, async () => {
  // Build 1 ends. Build 2 stops while ep9c runs on its 2nd chunk (jobs 1), as a killed build
  // process leaves it: the mark and the unit of a.js, no units.json. The build never ends and
  // nothing waits for it.
  const one = checkOptions({ ep9c: "fake-ep9c", jobs: 1 }, {});
  const b = makeBuild({ "a.js": {}, "b.js": {} });
  const unitRoot = path.join(b.dir, ".ep9u");
  await makeUnits(context(), ES(b.dir), b.bundle, one, fakeRunner().run);
  let reached;
  const atB = new Promise((r) => {
    reached = r;
  });
  const seen = [];
  const stop = fakeRunner({
    onCall: ({ name, opts }) => {
      seen.push([name, fs.existsSync(path.join(opts.cwd, ".ep9u", MARK))]);
      if (name !== "b.js") return undefined;
      reached();
      return new Promise(() => {});
    },
  });
  makeUnits(context(), ES(b.dir), b.bundle, one, stop.run).catch(() => {});
  await withTimeout(atB, 10000, "the 2nd ep9c call");
  const stopped = fs.readdirSync(unitRoot).sort();
  const markText = fs.existsSync(path.join(unitRoot, MARK)) ? fs.readFileSync(path.join(unitRoot, MARK), "utf8") : null;
  // The next build (b.js changed, a.js is no chunk now) passes and leaves only its own unit,
  // units.json and the mark.
  fs.writeFileSync(path.join(b.dir, "b.js"), "export const v = 'b2';\n");
  const f = fakeRunner();
  const index = await makeUnits(context(), ES(b.dir), { "b.js": b.bundle["b.js"] }, OPTS, f.run);
  assert.equal(f.calls.length, 1);
  assert.deepEqual(fs.readdirSync(unitRoot).sort(), [MARK, "b.js.ep9u", "units.json"]);
  assert.deepEqual(
    index.units.map((u) => [u.file, u.unit]),
    [["b.js", "b.js.ep9u"]],
  );
  assert.equal(fs.readFileSync(path.join(unitRoot, "b.js.ep9u"), "utf8"), "FAKEUNIT\nexport const v = 'b2';\n");
  // The stopped build: the mark was there before its first unit.
  assert.deepEqual(seen, [
    ["a.js", true],
    ["b.js", true],
  ]);
  assert.deepEqual(stopped, [MARK, "a.js.ep9u"]);
  assert.equal(markText, '{"format":"ep9-units","version":1}\n');
  assert.equal(fs.readFileSync(path.join(unitRoot, MARK), "utf8"), markText);

  // The units.json write fails (here a folder at its name, made while ep9c runs): the build
  // fails and leaves the mark and the units; the next build replaces them.
  const c = makeBuild({ "a.js": {}, "b.js": {} });
  const block = fakeRunner({
    onCall: ({ opts }) => {
      fs.mkdirSync(path.join(opts.cwd, ".ep9u", "units.json", "x"), { recursive: true });
    },
  });
  await assert.rejects(makeUnits(context(), ES(c.dir), c.bundle, OPTS, block.run), /rename .*units\.json/);
  const failed = fs.readdirSync(path.join(c.dir, ".ep9u")).sort();
  await makeUnits(context(), ES(c.dir), c.bundle, OPTS, fakeRunner().run);
  assert.deepEqual(failed, [MARK, "a.js.ep9u", "b.js.ep9u", "units.json"]);
  assert.deepEqual(fs.readdirSync(path.join(c.dir, ".ep9u")).sort(), [MARK, "a.js.ep9u", "b.js.ep9u", "units.json"]);
  assert.ok(fs.statSync(path.join(c.dir, ".ep9u", "units.json")).isFile());

  // The same files with no mark, a mark of another format or a mark that is not JSON, and no
  // units.json: not a folder the plugin made; refused before any process starts; its files stay.
  for (const mark of [null, '{"format":"other"}\n', "not json\n"]) {
    const u = makeBuild({ "a.js": {} });
    fs.mkdirSync(path.join(u.dir, ".ep9u"));
    fs.writeFileSync(path.join(u.dir, ".ep9u", "a.js.ep9u"), "FAKEUNIT\nold\n");
    if (mark !== null) fs.writeFileSync(path.join(u.dir, ".ep9u", MARK), mark);
    const before = tree(u.root);
    const g = fakeRunner();
    await assert.rejects(
      makeUnits(context(), ES(u.dir), u.bundle, OPTS, g.run),
      /\.ep9u is not empty and has no units\.json of this plugin/,
      String(mark),
    );
    assert.equal(g.calls.length, 0, String(mark));
    assert.deepEqual(tree(u.root), before, String(mark));
  }

  // A unit folder that the plugin made before it wrote the mark (units.json of this plugin, no
  // mark): still its own; replaced.
  const o = makeBuild({ "a.js": {} });
  fs.mkdirSync(path.join(o.dir, ".ep9u"));
  fs.writeFileSync(path.join(o.dir, ".ep9u", "old.js.ep9u"), "FAKEUNIT\nold\n");
  fs.writeFileSync(path.join(o.dir, ".ep9u", "units.json"), '{"format":"ep9-units","version":1}\n');
  await makeUnits(context(), ES(o.dir), o.bundle, OPTS, fakeRunner().run);
  assert.deepEqual(fs.readdirSync(path.join(o.dir, ".ep9u")).sort(), [MARK, "a.js.ep9u", "units.json"]);

  // A chunk whose unit needs a first folder with the name of the mark (also when only the case
  // differs): refused before any write.
  for (const name of [`${MARK}/x.js`, ".EP9-UNITS/x.js"]) {
    const d = makeBuild({ [name]: {} });
    const before = tree(d.root);
    const g = fakeRunner();
    await assert.rejects(
      makeUnits(context(), ES(d.dir), d.bundle, OPTS, g.run),
      /its unit needs the folder \.ep9u\/\.ep9-units, which is the owner mark of the unit folder; no unit is made/i,
      name,
    );
    assert.equal(g.calls.length, 0, name);
    assert.deepEqual(tree(d.root), before, name);
  }
});
