#!/usr/bin/env node
// The instruction counts and the peak memory of A1 EVAL-LAZY (`ep9 --lazy-eval`): what the
// switch costs where no text is an eval text (`slow`), and where every inner function of an eval
// text is called (`bad`). It only measures: no gate reads it, and it reads no time.
//
//   node .github/scripts/eval-lazy-ir.mjs slow [--only basic,box2d] [options]
//   node .github/scripts/eval-lazy-ir.mjs bad [--only big-flat,small] [--lazy on|force] [options]
//   node .github/scripts/eval-lazy-ir.mjs --self-test
//
//   options: --ep9 BIN (default target/release/ep9), --runs N (cachegrind runs per side, default
//            3), --rss-runs N (default 5), --jobs N (default: at most 4), --work DIR
//            (default: a temp dir, removed at the end), --jetstream DIR (default
//            third_party/bench-jetstream), --iterations N (slow only, default 5), --top N (the
//            lines of a function list, default 20), --lists 1 (after the tables: the --top largest
//            functions of both sides of every program, as tab-separated lines for a script)
//
//   slow   JetStream programs with no eval text, and with --only first-inspector the load of a
//          2 MB bundle through eval (its on/off ratio is the gain of the switch). tools/bench/jetstream/ep9-host.mjs --keep writes
//          the realm script of each one; that file runs on both sides.
//
//          | result of r = median Ir(on) / median Ir(off), s = the spread | word                |
//          |---------------------------------------------------------------|---------------------|
//          | s > 0.005                                                     | not steady          |
//          | |r - 1| <= max(0.001, s)                                      | no more work        |
//          | r above that                                                  | MORE WORK, with the |
//          |                                                               | function list       |
//          | r below that                                                  | less work           |
//
//          The driver asserts that a program has more iterations than its worst-case count (4 by
//          default), so --iterations is 5.
//
//   bad    generated programs (PROGRAMS below). The texts are string literals of the program file
//          and the calls come from outside the text: a call at the top level of the text would
//          make `on` compile it eagerly. The Ir and the RSS are those of the whole process.
//          off, on and force must print the same checksum, else the program is an ERROR.
//
// Counts: valgrind --tool=cachegrind --cache-sim=no with EP9_HASH_SEED=1 (the hash seed is
// random without it) and EP9_GC_HELPERS=0 (the sequential GC). Peak RSS: /usr/bin/time -f %M with
// no valgrind (EP9_MEM_TIME replaces it), the median. A spread is (max - min) / median of the
// runs, the larger one of the 2 sides: an RSS step inside it says nothing. A child that runs for 20
// minutes is killed and its program is an ERROR.
//
//          big-load makes the texts and evaluates none: the other counts of the same text minus
//          this one are the cost of the eval and the calls alone.
//
// Exit status: 0 = every program was measured (also when a ratio is above its line: the caller
// reads the table), 1 = an ERROR or a failed self-test, 2 = usage.

import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { t0Args } from "../../tools/bench/lib/t0.mjs";
import { parseCgLog, parseCgOut } from "./bench-set.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const CHILD_LIMIT_MS = 20 * 60 * 1000;

/** The cells of the A1 read that were slower with the switch on, in 1 run each. */
const SLOW = { basic: "Basic", box2d: "Box2D", "js-tokens": "js-tokens", flightplanner: "FlightPlanner" };

/** Programs of `slow` that run only when --only names them. */
const ON_DEMAND = { "first-inspector": "first-inspector-code-load" };

/** Program name -> { line, make }: `line` is the highest on/off ratio, null = information. */
const PROGRAMS = {
  "big-flat": { line: 1.35, make: () => arrayProgram([flatText(2000)], "all") },
  "big-nested": { line: 1.35, make: () => arrayProgram([nestedText(200, 9)], "all") },
  small: { line: 1.1, make: () => arrayProgram(smallTexts(10000), "all") },
  "big-none": { line: null, make: () => arrayProgram([flatText(2000)], "none") },
  "big-load": { line: null, make: () => arrayProgram([flatText(2000)], "load") },
  "big-one": { line: null, make: () => arrayProgram([flatText(2000)], "one") },
  same: { line: null, make: () => sameProgram(smallTexts(1)[0], 10000) },
  ...Object.fromEntries(
    [1, 4, 16, 64, 256].flatMap((k) =>
      ["all", "none"].map((calls) => [`ladder-${k}k-${calls}`, { line: null, make: () => arrayProgram(ladderTexts(k), calls) }]),
    ),
  ),
};

// ---- the generated programs --------------------------------------------------------------------

/** A fixed sequence of numbers (mulberry32): the same programs on every host. */
function rng(seed) {
  let a = seed >>> 0;
  return (n) => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) % n;
  };
}

/** One statement of a body: straight-line code on the numbers `t`, `a` and `b`. */
function statement(next, i) {
  const n = next(1000);
  switch (next(7)) {
    case 0: return `var o${i} = { k: a + ${n}, m: b * 3, n: "s${n}" }; t = (t + o${i}.k - o${i}.n.length) | 0;`;
    case 1: return `if (t > ${n}) { t = t - a * ${n % 9}; } else { t = t + b + ${n}; }`;
    case 2: return `var l${i} = [a, b, t, ${n}]; t = (t + l${i}.length * l${i}[2]) | 0;`;
    case 3: return `t = ((t << ${n % 7}) ^ (b >>> 1) ^ ${n}) | 0;`;
    case 4: return `var s${i} = "v" + (t & 255); t = (t + s${i}.charCodeAt(1) * ${n % 5}) | 0;`;
    case 5: return `t = Math.imul(t, ${n * 2 + 1}) + (a === ${n} ? 1 : 2) | 0;`;
    default: return `var q${i} = typeof a === "number" && b !== ${n}; t = q${i} ? t ^ ${n} : t;`;
  }
}

/** The body of a function: statements up to about `bytes`, then the return. */
function body(next, bytes, start = "var t = a ^ b;") {
  let s = start;
  for (let i = 0; s.length < bytes - 20; i++) s += "\n  " + statement(next, i);
  return s + "\n  return t | 0;";
}

const fn = (name, text) => `function ${name}(a, b) {\n  ${text}\n}\n`;

/** `names` as the completion value of the text: an array, so the top level makes no call. */
const list = (names) => `[${names.join(", ")}];\n`;

/** `n` functions of about 500 B. */
function flatText(n, id = 0) {
  const next = rng(1000 + id);
  const names = Array.from({ length: n }, (_, i) => `f${id}_${i}`);
  return names.map((f) => fn(f, body(next, 470))).join("") + list(names);
}

/** `n` functions, each with `inner` inner functions of about 500 B that it calls. */
function nestedText(n, inner) {
  const next = rng(2);
  const names = Array.from({ length: n }, (_, i) => `g${i}`);
  const outer = (f) => {
    const parts = Array.from({ length: inner }, (_, i) => fn(`i${i}`, body(next, 470)));
    const calls = parts.map((_, i) => `t = (t + i${i}(a, b + ${i})) | 0;`).join("\n  ");
    return fn(f, `${parts.join("  ")}  var t = a ^ b;\n  ${calls}\n  return t | 0;`);
  };
  return names.map(outer).join("") + list(names);
}

/** `n` different texts of 2 small functions. */
function smallTexts(n) {
  const next = rng(3);
  return Array.from({ length: n }, (_, i) => {
    const one = (f) => fn(f, `var t = a * ${i + 1}; ${statement(next, 0)} return t | 0;`);
    return one("p") + one("q") + list(["p", "q"]);
  });
}

/** 4 MiB of texts of about `kib` KiB. */
function ladderTexts(kib) {
  const each = Math.max(1, Math.round((kib * 1024) / 500));
  return Array.from({ length: (4 * 1024) / kib }, (_, i) => flatText(each, i));
}

/** A program that evaluates each text (not with `load`: the cost of the program file alone), calls `all`, `one` or `none` of its functions and prints the checksum. */
function arrayProgram(texts, calls) {
  const loop = {
    all: "for (var j = 0; j < fs.length; j++) sum = (Math.imul(sum, 31) + fs[j](i + 3, j)) | 0;",
    one: "sum = (Math.imul(sum, 31) + fs[0](i + 3, 5)) | 0;",
    none: "sum = (sum + fs.length) | 0;",
    load: "sum = (sum + fs.length) | 0;",
  }[calls];
  return `var texts = [\n${texts.map((t) => JSON.stringify(t)).join(",\n")}\n];
var sum = 0;
for (var i = 0; i < texts.length; i++) {
  var fs = ${calls === "load" ? "[]" : "(0, eval)(texts[i])"};
  ${loop}
}
print("sum", sum, texts.length);
`;
}

/** A program that evaluates one text `n` times and calls both functions each time. */
function sameProgram(text, n) {
  return `var text = ${JSON.stringify(text)};
var sum = 0;
for (var i = 0; i < ${n}; i++) {
  var fs = (0, eval)(text);
  for (var j = 0; j < fs.length; j++) sum = (Math.imul(sum, 31) + fs[j](i + 3, j)) | 0;
}
print("sum", sum, ${n});
`;
}

// ---- numbers -----------------------------------------------------------------------------------

export const median = (v) => {
  const s = [...v].sort((x, y) => x - y);
  return s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2;
};

/** The ratio on / off of the medians, and the larger (max - min) / median of the two sides. */
export function ratio(off, on) {
  const spread = (v) => (Math.max(...v) - Math.min(...v)) / median(v);
  return { r: median(on) / median(off), s: Math.max(spread(off), spread(on)) };
}

/** The word of a `slow` cell (the table in the header). */
export function slowWord({ r, s }) {
  if (s > 0.005) return "not steady";
  const tolerance = Math.max(0.001, s);
  if (Math.abs(r - 1) <= tolerance) return "no more work";
  return r > 1 ? "MORE WORK" : "less work";
}

/** The word of a ratio against its line; "info" without a line. */
export const lineWord = (r, line) => (line === null ? "info" : r <= line ? "within" : "ABOVE");

/** The `top` largest rows of [name, off, on], by |on - off|. */
export function largestDifferences(off, on, top) {
  const names = new Set([...off.keys(), ...on.keys()]);
  const rows = [...names].map((n) => [n, off.get(n)?.[0] ?? 0, on.get(n)?.[0] ?? 0]);
  return rows.sort((x, y) => Math.abs(y[2] - y[1]) - Math.abs(x[2] - x[1])).slice(0, top);
}

// ---- the runs ----------------------------------------------------------------------------------

/** Runs `cmd`: { code, stdout, stderr }. Rejects on a spawn error and at the time limit. */
function child(cmd, args, env = {}) {
  return new Promise((resolve, reject) => {
    const c = spawn(cmd, args, { env: { ...process.env, ...env }, cwd: ROOT, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    let late = false;
    const timer = setTimeout(() => {
      late = true;
      c.kill("SIGKILL");
    }, CHILD_LIMIT_MS);
    c.stdout.on("data", (d) => (stdout += d));
    c.stderr.on("data", (d) => (stderr = (stderr + d).slice(-8000)));
    c.on("error", (e) => {
      clearTimeout(timer);
      reject(new Error(`cannot run ${cmd}: ${e.message}`));
    });
    c.on("close", (code, signal) => {
      clearTimeout(timer);
      const what = `${path.basename(cmd)} ${args.map((a) => path.basename(a)).join(" ")}`;
      if (late) reject(new Error(`the 20 min limit ended: ${what}`));
      else if (code !== 0) reject(new Error(`${signal ?? `exit ${code}`}: ${what}: ${stderr.trim().split("\n").slice(-4).join(" / ")}`));
      else resolve({ stdout, stderr });
    });
  });
}

/** One cachegrind run: { ir, fns, stdout }. */
async function count(o, mode, file, stem) {
  const args = ["--tool=cachegrind", "--cache-sim=no", `--cachegrind-out-file=${stem}.out`, `--log-file=${stem}.log`];
  const env = { EP9_HASH_SEED: "1", EP9_GC_HELPERS: "0" };
  const { stdout } = await child("valgrind", [...args, o.ep9, ...t0Args(o.ep9), `--lazy-eval=${mode}`, file], env);
  const { ir } = parseCgLog(readFileSync(`${stem}.log`, "utf8"));
  if (ir === null) throw new Error(`no "I refs" line in ${path.basename(stem)}.log`);
  return { ir, fns: parseCgOut(readFileSync(`${stem}.out`, "utf8")).fns, stdout };
}

/** One run with no valgrind: the peak RSS in KiB and the output. */
async function rss(o, mode, file, stem) {
  const time = process.env.EP9_MEM_TIME || "/usr/bin/time";
  const { stdout } = await child(time, ["-f", "%M", "-o", `${stem}.rss`, o.ep9, ...t0Args(o.ep9), `--lazy-eval=${mode}`, file]);
  const kib = Number(readFileSync(`${stem}.rss`, "utf8").trim());
  if (!(kib > 0)) throw new Error(`${time} gave no peak RSS`);
  return { kib, stdout };
}

/** Runs `fn` on every item, at most `jobs` at a time. */
async function pool(items, jobs, run) {
  let next = 0;
  const worker = async () => {
    while (next < items.length) await run(items[next++]);
  };
  await Promise.all(Array.from({ length: Math.min(jobs, items.length) }, worker));
}

const M = (n) => (n / 1e6).toFixed(1);
const R = (n) => n.toFixed(4);
const table = (head, rows) =>
  [head, head.map(() => "---"), ...rows].map((r) => `| ${r.join(" | ")} |`).join("\n");

function printDifferences(name, off, on, top) {
  console.log(`\n${name}: the ${top} largest differences per function (M Ir)\n`);
  const rows = largestDifferences(off, on, top).map(([n, x, y]) => [`\`${n}\``, M(x), M(y), M(y - x)]);
  console.log(table(["Function", "off", "on", "on - off"], rows));
}

/** --lists: the `top` largest functions of a program, by the larger side: `L name off on function`. */
function printLists(lists, top) {
  for (const [name, off, on] of lists) {
    const names = new Set([...off.keys(), ...on.keys()]);
    const rows = [...names].map((n) => [n, off.get(n)?.[0] ?? 0, on.get(n)?.[0] ?? 0]);
    rows.sort((x, y) => Math.max(y[1], y[2]) - Math.max(x[1], x[2]));
    const total = (f) => [...f.values()].reduce((x, v) => x + v[0], 0);
    console.log(`\nLIST ${name} off ${total(off)} on ${total(on)}`);
    for (const [n, x, y] of rows.slice(0, top)) console.log(`L\t${name}\t${x}\t${y}\t${n}`);
  }
}

/** The realm script of a JetStream program (ep9-host.mjs --keep runs the program once). */
async function realmScript(o, name, dir) {
  mkdirSync(dir, { recursive: true });
  const host = path.join(ROOT, "tools/bench/jetstream/ep9-host.mjs");
  const cli = [`--test=${name}`, `--iteration-count=${o.iterations}`];
  await child(process.execPath, [host, "--ep9", o.ep9, "--keep", dir, o.jetstream, ...cli]);
  const file = path.join(dir, "realm-1.js");
  if (!existsSync(file)) throw new Error(`ep9-host.mjs wrote no realm-1.js for ${name}`);
  return file;
}

async function slow(o, work) {
  const rows = [];
  const lists = [];
  const all = [];
  const errors = [];
  await pool(o.only, o.jobs, async (key) => {
    try {
      const name = SLOW[key] ?? ON_DEMAND[key];
      const dir = path.join(work, key);
      const file = await realmScript(o, name, dir);
      const sides = { off: [], on: [] };
      for (let i = 0; i < o.runs; i++) {
        for (const mode of ["off", "on"]) sides[mode].push(await count(o, mode, file, path.join(dir, `${mode}-${i}`)));
      }
      const mem = { off: [], on: [] };
      for (let i = 0; i < o.rssRuns; i++) {
        for (const mode of ["off", "on"]) mem[mode].push((await rss(o, mode, file, path.join(dir, `${mode}-rss${i}`))).kib);
      }
      const irs = (m) => sides[m].map((x) => x.ir);
      const c = ratio(irs("off"), irs("on"));
      const word = slowWord(c);
      const text = readFileSync(file, "utf8");
      const uses = (re) => String((text.match(re) ?? []).length);
      const mib = (m) => (median(mem[m]) / 1024).toFixed(1);
      const m = ratio(mem.off, mem.on);
      const peak = [mib("off"), mib("on"), R(m.r), R(m.s)];
      rows.push([name, M(median(irs("off"))), M(median(irs("on"))), R(c.r), R(c.s), ...peak, uses(/\beval\s*\(/g), uses(/\bFunction\s*\(/g), word]);
      if (word === "MORE WORK") lists.push([name, sides.off[0].fns, sides.on[0].fns]);
      all.push([name, sides.off[0].fns, sides.on[0].fns]);
    } catch (e) {
      errors.push(`${key}: ${e.message}`);
    }
  });
  console.log(`\nslow: ${o.iterations} iterations, ${o.runs} cachegrind runs (M Ir) and ${o.rssRuns} RSS runs per side, medians\n`);
  const peak = ["RSS off (MiB)", "RSS on (MiB)", "RSS on/off", "RSS spread"];
  console.log(table(["Program", "off", "on", "on/off", "spread", ...peak, "`eval(`", "`Function(`", "Word"], rows.sort()));
  for (const [name, off, on] of lists) printDifferences(name, off, on, o.top);
  if (o.lists) printLists(all, o.top);
  return errors;
}

async function bad(o, work) {
  const rows = new Map();
  const errors = [];
  const none = { off: null, on: null };
  const all = new Map();
  await pool(o.only, o.jobs, async (key) => {
    try {
      const { line, make } = PROGRAMS[key];
      const file = path.join(work, `${key}.js`);
      writeFileSync(file, make());
      const stem = (m, i) => path.join(work, `${key}-${m}-${i}`);
      const sides = { off: [], on: [] };
      const mem = { off: [], on: [] };
      const outputs = new Set();
      const mode = (side) => (side === "on" ? o.lazy : "off");
      for (let i = 0; i < o.runs; i++) {
        for (const side of ["off", "on"]) sides[side].push(await count(o, mode(side), file, stem(side, i)));
      }
      for (let i = 0; i < o.rssRuns; i++) {
        for (const side of ["off", "on"]) mem[side].push(await rss(o, mode(side), file, stem(side, `rss${i}`)));
      }
      for (const m of ["off", "on", "force"]) outputs.add((await rss(o, m, file, stem(m, "out"))).stdout);
      for (const x of [...sides.off, ...sides.on, ...mem.off, ...mem.on]) outputs.add(x.stdout);
      if (outputs.size !== 1) throw new Error(`the outputs differ: ${[...outputs].map((t) => JSON.stringify(t.slice(0, 80))).join(", ")}`);
      if (!/^sum -?\d+ \d+\n$/.test([...outputs][0])) throw new Error(`not a checksum line: ${[...outputs][0].slice(0, 80)}`);
      const ir = (s) => sides[s].map((x) => x.ir);
      const kib = (s) => mem[s].map((x) => x.kib);
      const c = ratio(ir("off"), ir("on"));
      const r = ratio(kib("off"), kib("on"));
      const size = readFileSync(file).length;
      rows.set(key, [key, (size / 1024).toFixed(0), M(median(ir("off"))), M(median(ir("on"))), R(c.r), R(c.s), (median(kib("off")) / 1024).toFixed(1), (median(kib("on")) / 1024).toFixed(1), R(r.r), R(r.s), line ?? "-", lineWord(c.r, line), lineWord(r.r, line)]);
      if (key === "big-none") Object.assign(none, { off: sides.off[0].fns, on: sides.on[0].fns });
      all.set(key, [key, sides.off[0].fns, sides.on[0].fns]);
    } catch (e) {
      errors.push(`${key}: ${e.message}`);
    }
  });
  console.log(`\nbad: off against ${o.lazy}; ${o.runs} cachegrind runs and ${o.rssRuns} RSS runs per side, medians\n`);
  const head = ["Program", "File KiB", "Ir off (M)", "Ir on (M)", "Ir on/off", "spread", "RSS off (MiB)", "RSS on (MiB)", "RSS on/off", "RSS spread", "Line", "Ir", "RSS"];
  console.log(table(head, o.only.flatMap((k) => (rows.has(k) ? [rows.get(k)] : []))));
  if (none.on) {
    const total = (f) => [...f.values()].reduce((x, v) => x + v[0], 0);
    const all = total(none.on);
    const rowsOn = [...none.on].sort((x, y) => y[1][0] - x[1][0]).slice(0, o.top);
    console.log(`\nbig-none: the ${o.top} largest functions of the lazy side (${M(all)} M Ir; off ${M(total(none.off))})\n`);
    console.log(table(["Function", "M Ir", "% of on", "off M Ir"], rowsOn.map(([n, v]) => [`\`${n}\``, M(v[0]), ((100 * v[0]) / all).toFixed(1), M(none.off.get(n)?.[0] ?? 0)])));
    printDifferences("big-none", none.off, none.on, o.top);
  }
  if (o.lists) printLists(o.only.flatMap((k) => (all.has(k) ? [all.get(k)] : [])), o.top);
  return errors;
}

// ---- the self-test and the command line --------------------------------------------------------

function selfTest() {
  const bad = [];
  const is = (what, got, want) => {
    if (JSON.stringify(got) !== JSON.stringify(want)) bad.push(`${what}: ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
  };
  is("median of 3", median([30, 10, 20]), 20);
  is("median of 4", median([4, 1, 3, 2]), 2.5);
  is("ratio", ratio([100, 101, 99], [110, 110, 110]), { r: 1.1, s: 0.02 });
  is("steady and equal", slowWord({ r: 1.0009, s: 0 }), "no more work");
  is("equal within the spread", slowWord({ r: 0.997, s: 0.004 }), "no more work");
  is("more work", slowWord({ r: 1.0011, s: 0.0002 }), "MORE WORK");
  is("less work", slowWord({ r: 0.99, s: 0.0002 }), "less work");
  is("not steady", slowWord({ r: 1, s: 0.0051 }), "not steady");
  is("at the line", lineWord(1.35, 1.35), "within");
  is("above the line", lineWord(1.3501, 1.35), "ABOVE");
  is("no line", lineWord(9, null), "info");
  const off = new Map([["a", [10]], ["b", [5]], ["c", [1]]]);
  const on = new Map([["a", [11]], ["b", [1]], ["d", [3]]]);
  is("differences", largestDifferences(off, on, 2), [["b", 5, 1], ["d", 0, 3]]);

  // The generator: fixed text, the sizes of the header, valid code, and the same checksum here.
  for (const [name, { make }] of Object.entries(PROGRAMS)) {
    const p = make();
    is(`${name} is fixed`, p === make(), true);
    const lines = [];
    const print = (...a) => lines.push(a.join(" "));
    const env = new Function("print", `${p}\nreturn typeof texts === "undefined" ? [text] : texts;`);
    const texts = env(print);
    is(`${name} prints a checksum`, lines.length === 1 && /^sum -?\d+ \d+$/.test(lines[0]), true);
    is(`${name} top level makes no call`, texts.every((t) => /\n\[[\w, ]+\];\n$/.test(t)), true);
    const bytes = texts.reduce((n, t) => n + t.length, 0);
    const near = (want, pct) => Math.abs(bytes - want) <= (want * pct) / 100;
    if (name.startsWith("big-")) is(`${name} is about 1 MB (${bytes})`, near(1e6, 15), true);
    if (name.startsWith("ladder-")) is(`${name} is about 4 MiB (${bytes})`, near(4 << 20, 15), true);
    if (name === "small") is("small texts differ", new Set(texts).size, 10000);
  }
  for (const b of bad) console.error(`eval-lazy-ir: self-test: ${b}`);
  console.log(`eval-lazy-ir: self-test ${bad.length ? "FAILED" : "ok"} (${Object.keys(PROGRAMS).length} programs)`);
  return bad.length === 0;
}

function usage(msg) {
  console.error(`eval-lazy-ir: ${msg}\nusage: eval-lazy-ir.mjs slow|bad|--self-test [options] (see the header)`);
  process.exit(2);
}

function parseArgs(argv) {
  const o = {
    ep9: path.join(ROOT, "target/release/ep9"),
    only: null,
    lazy: "on",
    runs: 3,
    rssRuns: 5,
    jobs: Math.min(4, os.availableParallelism()),
    work: null,
    jetstream: path.join(ROOT, "third_party/bench-jetstream"),
    iterations: 5,
    top: 20,
    lists: false,
  };
  const [command, ...rest] = argv;
  const known = { slow: { ...SLOW, ...ON_DEMAND }, bad: PROGRAMS }[command];
  if (!known) usage(`unknown command ${command ?? "(none)"}`);
  const count = (a, v) => (/^[1-9]\d{0,3}$/.test(v) ? Number(v) : usage(`${a} needs a whole number from 1`));
  for (let i = 0; i < rest.length; i += 2) {
    const [a, v] = [rest[i], rest[i + 1]];
    if (v === undefined) usage(`${a} needs a value`);
    if (a === "--ep9") o.ep9 = path.resolve(v);
    else if (a === "--only") o.only = v.split(",");
    else if (a === "--lazy") o.lazy = ["on", "force"].includes(v) ? v : usage("--lazy is on or force");
    else if (a === "--runs") o.runs = count(a, v);
    else if (a === "--rss-runs") o.rssRuns = count(a, v);
    else if (a === "--jobs") o.jobs = count(a, v);
    else if (a === "--iterations") o.iterations = count(a, v);
    else if (a === "--top") o.top = count(a, v);
    else if (a === "--lists") o.lists = v === "1" || usage("--lists is 1");
    else if (a === "--work") o.work = path.resolve(v);
    else if (a === "--jetstream") o.jetstream = path.resolve(v);
    else usage(`unknown option ${a}`);
  }
  o.only ??= Object.keys(command === "slow" ? SLOW : known);
  for (const k of o.only) if (!Object.hasOwn(known, k)) usage(`unknown program ${k} (${Object.keys(known).join(", ")})`);
  return { command, o };
}

async function main() {
  if (process.argv[2] === "--self-test") process.exit(selfTest() ? 0 : 1);
  const { command, o } = parseArgs(process.argv.slice(2));
  if (!existsSync(o.ep9)) usage(`no ep9 binary at ${o.ep9}`);
  const build = await child(o.ep9, ["--version"]);
  console.log(`eval-lazy-ir ${command}: ${process.platform}-${process.arch}; ${build.stderr.trim()}; ${build.stdout.trim().split("\n").pop()}`);
  const work = o.work ?? mkdtempSync(path.join(os.tmpdir(), "ep9-eval-lazy-ir-"));
  mkdirSync(work, { recursive: true });
  let errors;
  try {
    errors = await (command === "slow" ? slow : bad)(o, work);
  } finally {
    if (!o.work) rmSync(work, { recursive: true, force: true });
  }
  for (const e of errors) console.log(`\nERROR ${e}`);
  process.exit(errors.length ? 1 : 0);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === path.resolve(process.argv[1])) await main();
