// node --test --test-timeout=60000 tools/rolldown-plugin-ep9/test/unit.test.mjs
// T1 of rolldown-plugin-ep9 (README "Tests"): the plugin logic with a fake runner in place of
// ep9c, a hand-made outputOptions, bundle and plugin context. No Rolldown, no ep9c, no network,
// no cargo: it runs on any host with node. Case folders: target/tmp/rolldown-plugin-ep9/.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { after, test } from "node:test";

import ep9Units from "../index.mjs";
import { runProcess } from "../lib/run.mjs";
import { buildDir, checkOptions, makeUnits, unitsJsonText } from "../lib/units.mjs";
import { caseDir, removeCaseDirs, ROOT, sha256, tree, withTimeout } from "./helpers.mjs";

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

test("units_json_is_sorted_and_stable", T, async () => {
  const files = {
    "main.js": { isEntry: true, imports: ["chunks/s.js", "node:fs", "/abs/ext.js"], dynamicImports: ["chunks/l.js", "https://x/y.js"] },
    "chunks/s.js": {},
    "chunks/l.js": { imports: ["chunks/s.js"] },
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
    ["chunks/l.js", "chunks/s.js", "main.js"],
  );
  for (const u of index.units) {
    assert.deepEqual(Object.keys(u), ["file", "unit", "sha256", "entry", "imports", "dynamicImports"]);
    assert.equal(u.unit, `${u.file}.ep9u`);
    assert.equal(u.sha256, sha256(fs.readFileSync(path.join(a.dir, ...u.file.split("/")))));
  }
  const main = index.units[2];
  assert.equal(main.entry, true);
  assert.deepEqual(main.imports, ["chunks/s.js"]);
  assert.deepEqual(main.dynamicImports, ["chunks/l.js"]);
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
  assert.throws(() => ep9Units({ ep9c: "" }), /option ep9c/);
  assert.throws(() => ep9Units([]), /options must be an object/);
  const d = checkOptions(undefined, {});
  assert.equal(d.ep9c, "ep9c");
  assert.equal(d.unitDir, ".ep9u");
  assert.equal(d.strict, true);
  assert.equal(d.timeoutMs, 120000);
  assert.ok(d.jobs >= 1 && d.jobs <= 4);
  assert.equal(checkOptions({}, { EP9C: "/opt/ep9c" }).ep9c, "/opt/ep9c");
  assert.equal(checkOptions({ ep9c: "x" }, { EP9C: "/opt/ep9c" }).ep9c, "x");
  assert.equal(checkOptions({ unitDir: "units/v1" }, {}).unitDir, "units/v1");
});

test("an_old_unit_dir_is_replaced_and_a_link_is_refused", T, async (t) => {
  const b = makeBuild({ "a.js": {} });
  const old = path.join(b.dir, ".ep9u", "gone", "old.js.ep9u");
  fs.mkdirSync(path.dirname(old), { recursive: true });
  fs.writeFileSync(old, "old");
  await makeUnits(context(), ES(b.dir), b.bundle, OPTS, fakeRunner().run);
  assert.ok(!fs.existsSync(old));
  assert.deepEqual(
    fs.readdirSync(path.join(b.dir, ".ep9u")).sort(),
    ["a.js.ep9u", "units.json"],
  );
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
  assert.deepEqual(fs.readdirSync(path.join(b.dir, ".ep9u")).sort(), ["main.js.ep9u", "units.json"]);
  // A relative dir or file is resolved from the build's cwd (Rolldown's cwd option), not from the
  // process directory.
  assert.equal(buildDir({ dir: "dist" }, b.root), b.dir);
  assert.equal(buildDir({ file: "dist/main.js" }, b.root), b.dir);
  assert.equal(buildDir({ dir: b.dir, file: "x/y.js" }, "/elsewhere"), b.dir);
  assert.equal(buildDir({}, b.root), null);
  const c = makeBuild({ "main.js": {} });
  await makeUnits(context(), { format: "es", dir: "dist" }, c.bundle, OPTS, fakeRunner().run, c.root);
  assert.ok(fs.existsSync(path.join(c.dir, ".ep9u", "main.js.ep9u")));
  await assert.rejects(makeUnits(context(), { format: "es" }, c.bundle, OPTS, fakeRunner().run), /no dir and no file/);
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
  assert.deepEqual(fs.readdirSync(path.join(b.dir, ".ep9u")).sort(), ["a.js.ep9u", "c.js.ep9u", "units.json"]);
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
