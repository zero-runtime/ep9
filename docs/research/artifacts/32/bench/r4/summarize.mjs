// Median, min, max of us_per_op and max_rss (MiB) per runtime and mode.
import fs from 'node:fs';
const rows = fs.readFileSync(process.argv[2], 'utf8').trim().split('\n').map((l) => JSON.parse(l));
const groups = new Map();
for (const r of rows) {
  const k = `${r.mode}|${r.runtime.split(' ')[0]}`;
  if (!groups.has(k)) groups.set(k, { mode: r.mode, rt: r.runtime, n: r.n, us: [], rss: [], check: r.check });
  const g = groups.get(k);
  g.us.push(r.us_per_op);
  g.rss.push(r.max_rss / 1048576);
}
const med = (a) => { const s = [...a].sort((x, y) => x - y); return s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2; };
const f = (x) => x.toFixed(1);
console.log('| mode | runtime | N | runs | us/op median | min | max | max RSS MiB median | check |');
console.log('|---|---|---|---|---|---|---|---|---|');
for (const g of groups.values()) {
  console.log(`| ${g.mode} | ${g.rt} | ${g.n} | ${g.us.length} | ${f(med(g.us))} | ${f(Math.min(...g.us))} | ${f(Math.max(...g.us))} | ${f(med(g.rss))} | ${g.check} |`);
}
