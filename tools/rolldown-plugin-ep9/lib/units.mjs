// The logic of rolldown-plugin-ep9 (README.md): the option check, the chunk names and the
// containment check, one `ep9c build --bytecode` for each chunk (through a runner: this file
// starts no child process), and units.json version 1.
//
//   writeBundle(outputOptions, bundle)          after Rolldown wrote every file
//     format not es ............ one warning, no file
//     outDir ................... dir, or the folder of file, else dist (Rolldown's default); a
//                                relative one from the build's cwd; each chunk file must be there
//     names .................... every chunk name checked before any write (one bad: error); no
//                                chunk or asset in the unit folder; no unit name is the folder
//                                of another unit
//     <outDir>/<unitDir> ....... a link or not a folder: error; not empty and no units.json and
//                                no .ep9-units mark of this plugin: error (it is not the plugin's);
//                                else removed and made again, the mark written first
//     each chunk, <= jobs at once:
//       sha256(file) -> ep9c build --bytecode ./<file> --module -o ./<unitDir>/<file>.ep9u
//                    -> exit 0, the same sha256, a unit file that is not empty
//     failures ................. strict: the unit folder removed, error; else a warning each
//     <unitDir>/units.json ..... last, by a temp file and a rename
//
// The plugin writes only below <outDir>/<unitDir>, reads only the chunk files of outDir and
// gives ep9c only paths of chunk files that Rolldown wrote, never a text (KR-2).
import { createHash, randomBytes } from "node:crypto";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";

// A pure function of lib/run.mjs (it starts no process): how the ep9c option names a program.
import { programPath } from "./run.mjs";

/** The plugin name (Rolldown shows it with each warning and error). */
export const PLUGIN_NAME = "ep9-units";
/** The index file in the unit folder. */
export const UNITS_JSON = "units.json";
/**
 * The owner mark in the unit folder: written right after the folder is made, before any unit, so
 * a build stopped later (or a units.json that cannot be written) leaves a folder that the next
 * build knows as its own.
 */
export const OWNER_MARK = ".ep9-units";
const OWNER_MARK_TEXT = `${JSON.stringify({ format: "ep9-units", version: 1 })}\n`;
/** The option names; any other name is an error. */
export const OPTION_NAMES = Object.freeze(["ep9c", "unitDir", "jobs", "strict", "timeoutMs", "baseline", "facts"]);

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

/** Code-unit order (the order of `<` on strings), so the order is the same on every host. */
const byCodeUnits = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

/**
 * Why `p` is not a relative path of `/` parts with no empty, `.` or `..` part, or null when it
 * is one. A backslash, a NUL, a leading `/` and a drive form (`C:`) are refused on every host.
 */
export function badRelPath(p) {
  if (typeof p !== "string") return "not a string";
  if (p === "") return "empty";
  if (p.includes("\0")) return "has a NUL character";
  if (p.includes("\\")) return "has a backslash (only / separates parts)";
  if (p.startsWith("/")) return "is absolute";
  if (/^[A-Za-z]:/.test(p)) return "is absolute (drive form)";
  for (const part of p.split("/")) {
    if (part === "") return "has an empty part";
    if (part === "." || part === "..") return `has a ${part} part`;
  }
  return null;
}

function integerIn(name, v, lo, hi) {
  if (!Number.isInteger(v) || v < lo || v > hi) {
    throw new TypeError(`${PLUGIN_NAME}: option ${name} must be an integer from ${lo} to ${hi}, not ${String(v)}`);
  }
}

/**
 * The options with their defaults (README "Options"). Throws a TypeError for an unknown name or
 * a bad value, so the plugin is not made. `cwd`: the folder a relative ep9c path is resolved from
 * (the process directory when the plugin is made).
 */
export function checkOptions(options, env = process.env, cwd = process.cwd()) {
  const o = options === undefined ? {} : options;
  if (o === null || typeof o !== "object" || Array.isArray(o)) {
    throw new TypeError(`${PLUGIN_NAME}: the options must be an object`);
  }
  for (const k of Object.keys(o)) {
    if (!OPTION_NAMES.includes(k)) {
      throw new TypeError(`${PLUGIN_NAME}: unknown option ${JSON.stringify(k)} (the options: ${OPTION_NAMES.join(", ")})`);
    }
  }
  const given = (k) => o[k] !== undefined;
  const ep9cGiven = given("ep9c") ? o.ep9c : env.EP9C || "ep9c";
  if (typeof ep9cGiven !== "string" || ep9cGiven === "") {
    throw new TypeError(`${PLUGIN_NAME}: option ep9c must be a string that is not empty`);
  }
  const ep9c = programPath(ep9cGiven, cwd);
  const unitDir = given("unitDir") ? o.unitDir : ".ep9u";
  const bad = badRelPath(unitDir);
  if (bad !== null) {
    throw new TypeError(
      `${PLUGIN_NAME}: option unitDir ${JSON.stringify(unitDir)} ${bad}; it must be a relative folder below the build directory`,
    );
  }
  const jobs = given("jobs") ? o.jobs : Math.min(4, os.availableParallelism());
  integerIn("jobs", jobs, 1, 64);
  const strict = given("strict") ? o.strict : true;
  if (typeof strict !== "boolean") {
    throw new TypeError(`${PLUGIN_NAME}: option strict must be true or false`);
  }
  const timeoutMs = given("timeoutMs") ? o.timeoutMs : 120000;
  integerIn("timeoutMs", timeoutMs, 1000, 3600000);
  const baseline = given("baseline") ? o.baseline : false;
  if (typeof baseline !== "boolean") {
    throw new TypeError(`${PLUGIN_NAME}: option baseline must be true or false`);
  }
  let facts = given("facts") ? o.facts : null;
  if (facts !== null) {
    if (typeof facts !== "string" || facts === "") {
      throw new TypeError(`${PLUGIN_NAME}: option facts must be a file name`);
    }
    if (!baseline) throw new TypeError(`${PLUGIN_NAME}: option facts is for native code: it needs baseline: true`);
    facts = path.resolve(cwd, facts);
  }
  return Object.freeze({ ep9c, unitDir, jobs, strict, timeoutMs, baseline, facts });
}

/** Rolldown's output dir when the output has no dir and no file (its OutputOptions.dir default). */
export const DEFAULT_DIR = "dist";

/**
 * The build directory: `outputOptions.dir`, else the folder of `outputOptions.file`, else
 * DEFAULT_DIR (Rolldown writes there when neither is set and gives writeBundle neither); a
 * relative one from `cwd` (Rolldown resolves them from the build's `cwd` option).
 */
export function buildDir(outputOptions, cwd = process.cwd()) {
  const base = path.resolve(cwd);
  const { dir, file } = outputOptions;
  if (typeof dir === "string" && dir !== "") return path.resolve(base, dir);
  if (typeof file === "string" && file !== "") return path.dirname(path.resolve(base, file));
  return path.resolve(base, DEFAULT_DIR);
}

/** True when `nameKey` (a lower-case `/` name) is the folder `dirKey` or is below it. */
const inFolder = (nameKey, dirKey) => nameKey === dirKey || nameKey.startsWith(`${dirKey}/`);

/**
 * One plan entry for each chunk of `bundle` (assets get none), sorted by file name. Throws an
 * Error (no file written, no process started) when a chunk name is not a safe relative path,
 * resolves outside `outDir`, or has a unit whose name is the folder of another unit (a.js and
 * a.js.ep9u/b.js), or when a chunk or an asset is in the unit folder, which each build removes.
 * Names are compared without case (the macOS and Windows defaults).
 */
export function planUnits(outDir, bundle, opts) {
  const entries = Object.values(bundle).filter((o) => o !== null && typeof o === "object");
  const unitKey = opts.unitDir.toLowerCase();
  for (const o of entries) {
    if (o.type !== "chunk" && typeof o.fileName === "string" && inFolder(o.fileName.toLowerCase(), unitKey)) {
      throw new Error(
        `${PLUGIN_NAME}: asset ${JSON.stringify(o.fileName)} is in the unit folder ${opts.unitDir}, which each build removes; set another unitDir; no unit is made`,
      );
    }
  }
  const chunks = entries.filter((o) => o.type === "chunk");
  chunks.sort((a, b) => byCodeUnits(a.fileName, b.fileName));
  const unitRoot = path.join(outDir, ...opts.unitDir.split("/"));
  const names = new Set();
  const plan = [];
  for (const c of chunks) {
    const file = c.fileName;
    const bad = badRelPath(file);
    if (bad !== null) throw new Error(`${PLUGIN_NAME}: chunk ${JSON.stringify(file)} ${bad}; no unit is made`);
    if (inFolder(file.toLowerCase(), unitKey)) {
      throw new Error(`${PLUGIN_NAME}: chunk ${JSON.stringify(file)} is in the unit folder ${opts.unitDir}; no unit is made`);
    }
    const abs = path.resolve(outDir, ...file.split("/"));
    const rel = path.relative(outDir, abs);
    if (rel === "" || rel === ".." || rel.startsWith(`..${path.sep}`) || path.isAbsolute(rel)) {
      throw new Error(`${PLUGIN_NAME}: chunk ${JSON.stringify(file)} is not below the build directory; no unit is made`);
    }
    names.add(file);
    plan.push({
      file,
      unit: `${file}.ep9u`,
      abs,
      unitAbs: `${path.join(unitRoot, ...file.split("/"))}.ep9u`,
      entry: c.isEntry === true,
      imports: Array.isArray(c.imports) ? c.imports : [],
      dynamicImports: Array.isArray(c.dynamicImports) ? c.dynamicImports : [],
    });
  }
  // A unit is a file in the unit folder; no folder on the way to another unit may have its name
  // (a.js -> a.js.ep9u, a.js.ep9u/b.js -> a.js.ep9u/b.js.ep9u), and no first folder may be
  // units.json (the index file) or .ep9-units (the owner mark).
  const unitOf = new Map(plan.map((p) => [p.unit.toLowerCase(), p.file]));
  for (const p of plan) {
    const parts = p.unit.split("/");
    for (let i = 1; i < parts.length; i++) {
      const folder = parts.slice(0, i).join("/");
      const key = folder.toLowerCase();
      let what = null;
      if (unitOf.has(key)) what = `the unit of chunk ${JSON.stringify(unitOf.get(key))}`;
      else if (i === 1 && key === UNITS_JSON) what = "the index file";
      else if (i === 1 && key === OWNER_MARK) what = "the owner mark of the unit folder";
      if (what !== null) {
        throw new Error(
          `${PLUGIN_NAME}: chunk ${JSON.stringify(p.file)}: its unit needs the folder ${opts.unitDir}/${folder}, which is ${what}; no unit is made`,
        );
      }
    }
  }
  // Only names of chunks of this bundle: an external id can be an absolute path.
  for (const p of plan) {
    p.imports = p.imports.filter((n) => names.has(n));
    p.dynamicImports = p.dynamicImports.filter((n) => names.has(n));
  }
  return plan;
}

/**
 * The text of units.json version 1 (README "units.json"): the entries sorted by file, a fixed key
 * order, 2 spaces, one newline at the end; no time, no host name and no absolute path.
 */
export function unitsJsonText(entries, opts) {
  const units = [...entries]
    .sort((a, b) => byCodeUnits(a.file, b.file))
    .map((e) => ({
      file: e.file,
      unit: e.unit,
      sha256: e.sha256,
      entry: e.entry,
      imports: [...e.imports],
      dynamicImports: [...e.dynamicImports],
    }));
  const index = {
    format: "ep9-units",
    version: 1,
    goal: "module",
    root: opts.unitDir
      .split("/")
      .map(() => "..")
      .join("/"),
    units,
  };
  return `${JSON.stringify(index, null, 2)}\n`;
}

/** True when `file` is a JSON file of this plugin (its format field). */
async function isOwnFile(file) {
  try {
    return JSON.parse(await fs.readFile(file, "utf8"))?.format === "ep9-units";
  } catch {
    return false;
  }
}

/** True when the unit folder has a units.json or an owner mark of this plugin: the plugin made it. */
async function isOwnUnitDir(unitRoot) {
  return (await isOwnFile(path.join(unitRoot, UNITS_JSON))) || (await isOwnFile(path.join(unitRoot, OWNER_MARK)));
}

/**
 * Removes `<outDir>/<unitDir>` and makes it again, with only the owner mark in it. Refuses (fail)
 * when the unit folder or a folder on its way is a link or not a folder (the plugin never follows
 * a link out of outDir), and when the unit folder is not empty and has no units.json and no owner
 * mark of this plugin: the plugin removes only a unit folder that it made (a strict build that
 * fails leaves none; a stopped build leaves the mark).
 */
async function freshUnitDir(outDir, unitDir, fail) {
  let cur = outDir;
  let exists = false;
  for (const part of unitDir.split("/")) {
    cur = path.join(cur, part);
    let st = null;
    try {
      st = await fs.lstat(cur);
    } catch (e) {
      if (e.code !== "ENOENT") throw e;
    }
    exists = st !== null;
    if (st === null) break;
    if (st.isSymbolicLink() || !st.isDirectory()) {
      fail(`${PLUGIN_NAME}: ${cur} is a link or not a folder; units are written only in a real folder below the build directory`);
    }
  }
  const unitRoot = path.join(outDir, ...unitDir.split("/"));
  if (exists && (await fs.readdir(unitRoot)).length > 0 && !(await isOwnUnitDir(unitRoot))) {
    fail(
      `${PLUGIN_NAME}: ${unitRoot} is not empty and has no ${UNITS_JSON} of this plugin and no ${OWNER_MARK} mark; it removes only a unit folder that it made: remove the folder or set another unitDir`,
    );
  }
  await fs.rm(unitRoot, { recursive: true, force: true });
  await fs.mkdir(unitRoot, { recursive: true });
  await fs.writeFile(path.join(unitRoot, OWNER_MARK), OWNER_MARK_TEXT, { flag: "wx" });
  return unitRoot;
}

/** Writes `text` to `file` through a new temp file beside it and a rename. */
async function writeAtomic(file, text) {
  const tmp = path.join(path.dirname(file), `.${path.basename(file)}.${process.pid}.${randomBytes(4).toString("hex")}.tmp`);
  try {
    await fs.writeFile(tmp, text, { flag: "wx" });
    await fs.rename(tmp, file);
  } catch (e) {
    await fs.rm(tmp, { force: true });
    throw e;
  }
}

/** The unit of one chunk: { ok, sha256, stderr, why }. Never throws. */
async function oneChunk(p, outDir, opts, run) {
  let before;
  try {
    before = await fs.readFile(p.abs);
  } catch (e) {
    return { ok: false, sha256: null, stderr: "", why: `cannot read the chunk file: ${e.message}` };
  }
  const h1 = sha256(before);
  const bad = (why) => ({ ok: false, sha256: h1, stderr: "", why });
  try {
    await fs.mkdir(path.dirname(p.unitAbs), { recursive: true });
  } catch (e) {
    return bad(`cannot make the folder of the unit: ${e.message}`);
  }
  // Paths start with "./": a chunk name can start with "-", which ep9c reads as an option.
  const kind = opts.baseline ? "--baseline" : "--bytecode";
  const args = ["build", kind, `./${p.file}`, "--module", "-o", `./${opts.unitDir}/${p.unit}`];
  if (opts.facts !== null) args.push("--facts", opts.facts);
  let res;
  try {
    res = await run(opts.ep9c, args, { cwd: outDir, timeoutMs: opts.timeoutMs });
  } catch (e) {
    return bad(e.message);
  }
  const stderr = String(res.stderr ?? "");
  if (res.code !== 0) return bad(`ep9c exit ${res.code}${stderr.trim() ? `: ${stderr.trim()}` : ""}`);
  let after;
  try {
    after = await fs.readFile(p.abs);
  } catch (e) {
    return bad(`cannot read the chunk file again: ${e.message}`);
  }
  if (sha256(after) !== h1) return bad("the chunk changed while ep9c ran");
  let st = null;
  try {
    st = await fs.stat(p.unitAbs);
  } catch {
    st = null;
  }
  if (st === null || !st.isFile() || st.size === 0) return bad("ep9c exit 0, but the unit file is not there or is empty");
  return { ok: true, sha256: h1, stderr, why: null };
}

/**
 * The writeBundle work (README). `ctx` is the plugin context (`warn`; `error` throws), `run` is
 * runProcess of lib/run.mjs (a fake in the tests), `cwd` is the build's cwd. Returns the units.json
 * object, or null when the format gets no units.
 */
export async function makeUnits(ctx, outputOptions, bundle, opts, run, cwd = process.cwd()) {
  const fail = (msg) => {
    ctx.error(msg);
    throw new Error(msg);
  };
  const format = outputOptions.format;
  if (format !== "es") {
    ctx.warn(`${PLUGIN_NAME}: format ${format}: no unit; only es output gets units`);
    return null;
  }
  const outDir = buildDir(outputOptions, cwd);
  let plan;
  try {
    plan = planUnits(outDir, bundle, opts);
  } catch (e) {
    fail(e.message);
  }
  // Each chunk file is in outDir before anything is removed or written (the folder is right).
  for (const p of plan) {
    const st = await fs.stat(p.abs).catch(() => null);
    if (st === null || !st.isFile()) {
      fail(`${PLUGIN_NAME}: chunk ${JSON.stringify(p.file)} is not a file in the build directory ${outDir}; no unit is made`);
    }
  }
  const unitRoot = await freshUnitDir(outDir, opts.unitDir, fail);

  // At most `jobs` processes at one time; the results are kept by chunk index, so no output
  // depends on which process ends first.
  const results = new Array(plan.length);
  let next = 0;
  const worker = async () => {
    while (next < plan.length) {
      const i = next++;
      results[i] = await oneChunk(plan[i], outDir, opts, run);
    }
  };
  await Promise.all(Array.from({ length: Math.min(opts.jobs, plan.length) }, worker));

  // Each different stderr line of the good runs once (ep9c's dirty-build warning comes N times).
  const shown = new Set();
  for (const r of results) {
    if (!r.ok) continue;
    for (const raw of r.stderr.split(/\r?\n/)) {
      const line = raw.trimEnd();
      if (line === "" || shown.has(line)) continue;
      shown.add(line);
      ctx.warn(line);
    }
  }

  const failed = [];
  results.forEach((r, i) => {
    if (!r.ok) failed.push([plan[i], r]);
  });
  if (failed.length > 0) {
    if (opts.strict) {
      await fs.rm(unitRoot, { recursive: true, force: true });
      const [p, r] = failed[0];
      fail(`${PLUGIN_NAME}: no unit for ${failed.length} of ${plan.length} chunks; the first, ${p.file}: ${r.why}`);
    }
    for (const [p, r] of failed) {
      await fs.rm(p.unitAbs, { force: true });
      ctx.warn(`${PLUGIN_NAME}: ${p.file}: no unit: ${r.why}`);
    }
  }

  const entries = plan.map((p, i) => ({
    file: p.file,
    unit: results[i].ok ? p.unit : null,
    sha256: results[i].sha256,
    entry: p.entry,
    imports: p.imports,
    dynamicImports: p.dynamicImports,
  }));
  const text = unitsJsonText(entries, opts);
  await writeAtomic(path.join(unitRoot, UNITS_JSON), text);
  return JSON.parse(text);
}
