// node checks/run.mjs <runs> <out.json> <node>   (in programs/, after build.sh): every engine in turn, <runs> times.
// It takes the best round of each process. The table has the median over the processes, and lowest-highest.
import { spawnSync } from "node:child_process";
import { existsSync, writeFileSync } from "node:fs";
const runs = Number(process.argv[2]), out = process.argv[3], NODE = process.argv[4];
const programs = ["nbody", "polymorph", "saxpy", "u8", "fib", "matmul"];
const engines = [["node", n => [NODE, `js/${n}.js`]], ["node-declare", n => [NODE, `js-declare/${n}.js`]]];
for (const cpu of ["", "-native"]) for (const f of ["c", "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8"]) engines.push([f + cpu, n => [`bin/${f}${cpu}/${n}`]]);
const all = {};
for (let r = 0; r < runs; r++) for (const p of programs) {
  const list = r % 2 ? [...engines].reverse() : engines;
  for (const [name, cmd] of list) {
    const c = cmd(p); if (c[0].startsWith("bin/") && !existsSync(c[0])) continue;
    const t = spawnSync(c[0], c.slice(1), { encoding: "utf8" }); if (t.status !== 0) { console.log("FAILED", p, name, t.stderr); continue; }
    const best = {}; const results = [];
    for (const l of t.stdout.split("\n")) { const w = l.split(" ");
      if (w[0] === "time") best[""] = Math.min(best[""] ?? 1e9, +w[2]);
      if (w[0] === "part") best["/" + w[1]] = Math.min(best["/" + w[1]] ?? 1e9, +w[3]);
      if (w[0] === "result") results.push(p === "matmul" ? w.slice(1, 3).join(" ") : w.slice(1).join(" ")); }
    for (const k in best) { const key = p + k; ((all[key] ??= {})[name] ??= { ms: [], results: "" }).ms.push(best[k]); all[key][name].results = results.join("|"); }
  }
}
const med = a => [...a].sort((x, y) => x - y)[a.length >> 1];
for (const key in all) { const ref = all[key].node; const base = med(ref.ms); console.log(`\n${key}: node ${base.toFixed(1)} ms`);
  for (const e in all[key]) { const x = all[key][e], m = med(x.ms); console.log(`  ${e.padEnd(13)} ${m.toFixed(2).padStart(8)} ms  ${(base / m).toFixed(2).padStart(6)}x  [${Math.min(...x.ms).toFixed(2)}-${Math.max(...x.ms).toFixed(2)}]${x.results === ref.results ? "" : "  OTHER RESULT"}`); } }
writeFileSync(out, JSON.stringify(all));
