// usage: node splaygc.mjs <realm file> <reps> <name>=<ep9 binary>[,ENV=VALUE]...: the times of the iterations of one JetStream realm, with the GC phases of the process.
import { spawnSync } from "node:child_process";
import os from "node:os";
import fs from "node:fs";
const [file, reps, ...cfgs] = process.argv.slice(2);
console.log(os.cpus()[0].model, os.cpus().length, "cpus");
const cs = cfgs.map((c) => { const [name, rest] = c.split(/=(.*)/s); const [bin, ...env] = rest.split(","); return { name, bin, env: Object.fromEntries(env.map((e) => e.split("="))) }; });
for (let r = 0; r < +reps; r++) for (let i = 0; i < cs.length; i++) {
  const c = cs[(i + r) % cs.length];
  const p = spawnSync(c.bin, ["--gc-stats=phases", file], { encoding: "utf8", maxBuffer: 1 << 28, env: { ...process.env, ...c.env } });
  const dg = p.stderr.split("\n").filter((l) => l.startsWith("diag "));
  if (dg.length) fs.writeFileSync(`out/${c.name}-${r}.txt`, dg.join("\n") + "\n");
  const m = /"resolve":\[([^\]]*)\]/.exec(p.stdout);
  if (!m) { console.log(c.name, "no result", p.status, p.stdout.slice(0, 200), p.stderr.slice(0, 300)); continue; }
  const t = m[1].split(",").map(Number);
  const slow = t.map((v, k) => [k, Math.round(v)]).filter(([, v]) => v > 130).map(([k, v]) => `#${k}:${v}`);
  const ph = [...p.stderr.matchAll(/gc-phase v=1 kind=(\w+) (.*)/g)].map(([, k, f]) => {
    const o = Object.fromEntries(f.trim().split(" ").map((x) => x.split("="))); const ms = (x) => Math.round(+x / 1e6); const mb = (x) => Math.round(+x / 1048576);
    return k === "lazy" ? `lazy ${ms(o.sweep_ns)}ms/${o.pages}p` : `${k} n=${o.gcs} pause=${ms(o.pause_ns)} max=${ms(o.max_pause_ns)} pre=${ms(o.pre_ns)} roots=${ms(o.roots_ns)} mark=${ms(o.mark_ns)} weak=${ms(o.weak_ns)} sweep=${ms(o.sweep_ns)} marked=${mb(o.marked_bytes)}MB`;
  });
  console.log(`${c.name.padEnd(10)} rep ${r} total ${Math.round(t.reduce((a, b) => a + b, 0))} slow [${slow.join(" ")}] | ${ph.join(" | ")}`);
}
