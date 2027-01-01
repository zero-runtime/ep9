// The harness. No packages. Runs programs with several engines and compares them with a reference (the first engine).
//
//   node run.mjs --engine 'node=/path/node {ts}' --engine 'c=bin/c/{name}' [more engines] [options]
//   node run.mjs --engines engines.json          a list of [name, command] pairs, or of {name, command, runs}
//
//   in a command:  {name} the program name     {ts} the .ts file          {root} this folder
//                  {js} types removed          {js-declare} types and class fields removed (see build.sh)
//   --programs a,b     only these (default: all in ts/)
//   --runs 5           runs of each program; 'name@1=command' sets another number for one engine (for slow ones)
//   --cpus 2-5         cores for all processes (Linux). node uses helper threads: give it more than one core
//   --timeout 120      seconds for one process
//   --out results      folder for table.md and raw.json
//
// An engine without a file for a program is shown as "none". Compile first; do not put the compiler into the command.
// The runs go in turn: run 1 of every engine, then run 2 (with another order), so slow drift hits all engines.
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { cpus as cpuList, loadavg } from "node:os";
import { basename, dirname, isAbsolute, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const GROUPS = {
  "a: a C compiler can win big or drop the work": ["loopsum", "nested", "deadwork", "saxpy", "matmul", "u8"],
  "b: numbers and objects": ["nbody", "mandelbrot", "spectralnorm", "fib", "raytrace"],
  "c: everyday code": ["strings", "mapset", "objects", "closures", "polymorph", "alloc"],
  "d: 64-bit whole numbers": ["bigint64"],
  "e: variants that a compiler can not fold": ["loopsum-dep", "loopsum-half", "deadwork-read", "polymorph-state", "closures-pick", "mapset-frac"],
  "start only": ["hello", "hello-time"],
};

const engines = [];
const options = { programs: "", runs: "5", cpus: "", timeout: "120", out: "results" };
function addEngine(name, command, runs) {
  const m = /^(.*)@(\d+)$/.exec(name);
  engines.push({ name: m ? m[1] : name, runs: runs ?? (m ? Number(m[2]) : 0), command });
}
const args = process.argv.slice(2);
while (args.length) {
  const flag = args.shift();
  const value = args.shift();
  if (value === undefined) fail(`no value for ${flag}`);
  if (flag === "--engine") {
    const at = value.indexOf("=");
    if (at < 1) fail(`--engine needs name=command: ${value}`);
    addEngine(value.slice(0, at), value.slice(at + 1));
  } else if (flag === "--engines") {
    for (const e of JSON.parse(readFileSync(value, "utf8"))) {
      Array.isArray(e) ? addEngine(e[0], e[1]) : addEngine(e.name, e.command, e.runs);
    }
  } else if (flag.slice(2) in options) options[flag.slice(2)] = value;
  else fail(`unknown option ${flag}`);
}
if (!engines.length) fail("give at least one --engine; the first one is the reference");
const measure = join(root, "bin/measure");
if (!existsSync(measure)) fail("run build.sh first");
const runs = Number(options.runs);
const all = Object.values(GROUPS).flat();
const known = readdirSync(join(root, "ts")).map((f) => basename(f, ".ts"));
const programs = options.programs ? options.programs.split(",") : all;
for (const p of programs) if (!known.includes(p)) fail(`no program ${p}`);

function fail(text) {
  console.error(text);
  process.exit(2);
}

function commandFor(engine, name) {
  const words = engine.command.match(/"[^"]*"|'[^']*'|\S+/g).map((w) => w.replace(/^(["'])(.*)\1$/, "$2"));
  const out = words.map((w) =>
    w
      .replaceAll("{name}", name)
      .replaceAll("{ts}", join(root, "ts", name + ".ts"))
      .replaceAll("{js}", join(root, "js", name + ".js"))
      .replaceAll("{js-declare}", join(root, "js-declare", name + ".js"))
      .replaceAll("{root}", root),
  );
  if (out[0].includes("/") && !isAbsolute(out[0])) out[0] = resolve(root, out[0]);
  return out;
}

function runOnce(engine, name) {
  const command = commandFor(engine, name);
  if (command[0].includes("/") && !existsSync(command[0])) return { status: "none" };
  const pin = options.cpus ? ["-c", options.cpus] : [];
  const p = spawnSync(measure, [...pin, "-t", options.timeout, ...command], {
    cwd: root,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe", "pipe"],
    maxBuffer: 1 << 26,
  });
  const line = p.output?.[3]?.trim();
  if (!line) fail(`the measuring helper failed: ${p.stderr}`);
  const [wall, user, system, kib, code, signal, late] = line.split(" ").map(Number);
  const r = { wall, cpu: user + system, mib: kib / 1024, rounds: [], parts: {}, result: "", status: "ok" };
  const result = [];
  for (const l of p.stdout.split(/\r?\n/)) {
    const w = l.split(" ");
    if (w[0] === "time") r.rounds.push(Number(w[2]));
    else if (w[0] === "part") (r.parts[w[1]] ??= []).push(Number(w[3]));
    else if (l) result.push(l);
  }
  r.result = result.join("\n");
  if (late) r.status = "timeout";
  else if (code !== 0) r.status = signal ? `signal ${signal}` : `exit ${code}`;
  if (r.status !== "ok") r.error = p.stderr.slice(0, 500);
  return r;
}

const median = (a) => {
  const s = [...a].sort((x, y) => x - y);
  const m = s.length >> 1;
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
};

const load = loadavg();
const raw = {};
for (let run = 0; run < runs; run++) {
  for (const name of programs) {
    for (let i = 0; i < engines.length; i++) {
      const e = engines[(i + run) % engines.length];
      if (run >= (e.runs || runs)) continue;
      const list = ((raw[name] ??= {})[e.name] ??= []);
      if (list.length && list[0].status !== "ok") continue; // Failed or missing once: do not try again.
      const r = runOnce(e, name);
      list.push(r);
      const best = r.rounds?.length ? `best ${Math.min(...r.rounds).toFixed(2)} ms` : "";
      process.stderr.write(`run ${run + 1} ${name} ${e.name}: ${r.status} ${best}\n`);
    }
  }
}

// One summary for each program and engine; a part ("u8/sum") has only best and first.
const reference = engines[0].name;
const summary = {};
const unsteady = [];
for (const name of programs) {
  const expected = raw[name][reference][0].result;
  for (const e of engines) {
    const list = raw[name][e.name];
    const good = list.filter((r) => r.status === "ok");
    const s = { status: list[0].status };
    if (good.length === list.length) {
      const wrong = good.find((r) => r.result !== expected);
      if (raw[name][reference][0].status !== "ok") s.status = "no reference";
      else if (wrong) {
        s.status = "WRONG";
        const want = expected.split("\n");
        const got = wrong.result.split("\n");
        const at = want.findIndex((l, i) => l !== got[i]);
        s.difference = at < 0 ? `more lines than ${reference}` : `${reference}: ${want[at]}  |  ${e.name}: ${got[at] ?? "nothing"}`;
      }
      s.whole = median(good.map((r) => r.wall));
      s.mib = median(good.map((r) => r.mib));
      s.cpu = median(good.map((r) => r.cpu));
      if (good[0].rounds.length) {
        s.best = Math.min(...good.flatMap((r) => r.rounds));
        s.first = median(good.map((r) => r.rounds[0]));
        s.middle = median(good.flatMap((r) => r.rounds));
        const bests = good.map((r) => Math.min(...r.rounds));
        if (s.best > 5 && Math.max(...bests) > 1.3 * Math.min(...bests)) unsteady.push(`${name} ${e.name}`);
      }
      s.parts = {};
      for (const part of Object.keys(good[0].parts)) {
        s.parts[part] = {
          best: Math.min(...good.flatMap((r) => r.parts[part])),
          first: median(good.map((r) => r.parts[part][0])),
        };
      }
    } else if (s.status === "ok") s.status = list.find((r) => r.status !== "ok").status;
    (summary[name] ??= {})[e.name] = s;
  }
}

// A round far under a millisecond, while the reference needs real time: the compiler removed the work.
const GONE = 0.02;
function ratio(ref, mine) {
  if (!(ref > 0) || mine === undefined) return null;
  if (mine < GONE && ref > 1) return { gone: true };
  return { value: ref / mine };
}
const x = (v) => (v >= 100 ? v.toFixed(0) : v >= 10 ? v.toFixed(1) : v.toFixed(2)) + "x";
const ms = (v) => (v === undefined ? "" : v >= 100 ? v.toFixed(0) : v >= 1 ? v.toFixed(1) : v.toFixed(4));
function cell(s, r) {
  if (s.status !== "ok" && s.status !== "WRONG") return s.status;
  const text = r === null ? "" : r.gone ? "work gone" : x(r.value);
  return s.status === "WRONG" ? `${text} WRONG` : text;
}

const others = engines.slice(1).map((e) => e.name);
const out = [];
out.push(`# Results`, "");
out.push(`- machine: ${cpuList()[0]?.model}, ${cpuList().length} cores, ${process.platform} ${process.arch}; cores used: ${options.cpus || "not pinned"}`);
if (unsteady.length) {
  out.push(
    `- WARNING: the machine is not steady: in ${unsteady.length} cases the best rounds of two runs differ by more than 1.3x (${unsteady.slice(0, 8).join(", ")}${unsteady.length > 8 ? ", ..." : ""}). Do not trust small differences.`,
  );
}
out.push(`- load of the machine at the start: ${load.map((v) => v.toFixed(1)).join(" ")}`);
out.push(`- ${new Date().toISOString()}; ${runs} runs of each program, 5 rounds in each`);
for (const e of engines) out.push(`- ${e.name}${e.runs ? ` (${e.runs} runs)` : ""}: \`${e.command}\``);
out.push("");

function ratioTable(title, pick, pickPart) {
  if (!others.length) return;
  out.push(`## ${title}`, "", `| program | ${reference} ms | ${others.join(" | ")} |`, `|---|---:|${others.map(() => "---:|").join("")}`);
  const means = [];
  for (const [group, names] of Object.entries(GROUPS)) {
    const values = Object.fromEntries(others.map((o) => [o, []]));
    let rows = 0;
    for (const name of names) {
      if (!programs.includes(name)) continue;
      const ref = summary[name][reference];
      if (pick(ref) === undefined) continue;
      rows++;
      const row = others.map((o) => {
        const s = summary[name][o];
        const r = ratio(pick(ref), pick(s));
        const gone = ratio(ref.best, s.best)?.gone; // Also keep it out of the mean of the whole process.
        if (r?.value && !gone && s.status === "ok") values[o].push(r.value);
        return cell(s, r) + (r?.value && gone ? " (work gone)" : "");
      });
      out.push(`| **${name}** | ${ms(pick(ref))} | ${row.join(" | ")} |`);
      for (const part of pickPart ? Object.keys(ref.parts ?? {}) : []) {
        const cells = others.map((o) => cell(summary[name][o], ratio(ref.parts[part].best, summary[name][o].parts?.[part]?.best)));
        out.push(`| ${name}/${part} | ${ms(ref.parts[part].best)} | ${cells.join(" | ")} |`);
      }
    }
    if (rows > 1) {
      means.push(
        `| ${group} | | ${others
          .map((o) => {
            const v = values[o];
            return v.length ? `${x(Math.exp(v.reduce((a, b) => a + Math.log(b), 0) / v.length))} (${v.length} of ${rows})` : "";
          })
          .join(" | ")} |`,
      );
    }
  }
  if (means.length) out.push(...means.map((m) => m.replace("| ", "| geometric mean, ")));
  out.push("");
}

ratioTable(`Best round: how many times faster than ${reference} (above 1 = faster)`, (s) => s.best, true);
ratioTable(`Median round: how many times faster than ${reference}`, (s) => s.middle, false);
ratioTable(`First round: how many times faster than ${reference}`, (s) => s.first, false);
ratioTable(`Whole process: how many times faster than ${reference}`, (s) => s.whole, false);
out.push(
  "A mean leaves out: work that is gone, wrong results, failed programs. (5 of 6) says how many programs are in it.",
  "",
  "## All numbers",
  "",
  "best = the best round of all runs; median = the median of all rounds; first, whole, CPU, memory = the median of the runs.",
  "",
  "| program | engine | best ms | median ms | first ms | whole process ms | CPU ms | peak memory MiB | results |",
  "|---|---|---:|---:|---:|---:|---:|---:|---|",
);
for (const name of programs) {
  for (const e of engines) {
    const s = summary[name][e.name];
    if (s.status === "none") continue;
    out.push(`| ${name} | ${e.name} | ${ms(s.best)} | ${ms(s.middle)} | ${ms(s.first)} | ${ms(s.whole)} | ${ms(s.cpu)} | ${s.mib?.toFixed(1) ?? ""} | ${s.status === "ok" ? "same" : s.status} |`);
  }
}
const problems = [];
for (const name of programs) {
  for (const e of engines) {
    const s = summary[name][e.name];
    if (s.difference) problems.push(`- ${name}, ${e.name}: ${s.difference}`);
    const failed = raw[name][e.name].find((r) => r.error);
    if (failed) problems.push(`- ${name}, ${e.name}: ${failed.status}: ${failed.error.split("\n").slice(0, 3).join(" / ")}`);
  }
}
if (problems.length) out.push("", "## Differences and failures", "", ...problems);

const folder = resolve(options.out);
mkdirSync(folder, { recursive: true });
writeFileSync(join(folder, "table.md"), out.join("\n") + "\n");
writeFileSync(join(folder, "raw.json"), JSON.stringify({ engines, options, load, date: new Date().toISOString(), summary, raw }, null, 1));
console.log(out.join("\n"));
