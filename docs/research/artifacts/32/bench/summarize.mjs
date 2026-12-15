import fs from 'node:fs'
const rows = (f) => fs.readFileSync(f, 'utf8').trim().split('\n').map((l) => JSON.parse(l))
const med = (xs) => { const s = [...xs].sort((a, b) => a - b); const n = s.length; return n % 2 ? s[(n - 1) / 2] : (s[n / 2 - 1] + s[n / 2]) / 2 }
const fmt = (x, d = 0) => x.toFixed(d)
const out = []
for (const base of process.argv.slice(2)) {
  const ph = rows(base + '.jsonl'), tm = rows(base + '.time.jsonl')
  const names = [...new Set(tm.map((r) => r.label.split('#')[0]))]
  for (const n of names) {
    const T = tm.filter((r) => r.label.startsWith(n + '#') && !r.label.endsWith('#warm'))
    const P = ph.filter((r) => r.label.startsWith(n + '#') && !r.label.endsWith('#warm'))
    const wall = T.map((r) => r.wall), cpu = T.map((r) => r.user + r.sys)
    const k = (key) => med(P.map((r) => r[key]))
    out.push({ config: n, runs: T.length,
      wall_med: fmt(med(wall)), wall_min: fmt(Math.min(...wall)), wall_max: fmt(Math.max(...wall)),
      cpu_s_med: fmt(med(cpu), 2), rss_MB_med: fmt(med(T.map((r) => r.maxrssMB))),
      workers: k('workersSpawned'), startup_sum: fmt(k('startupTimeSum')), startup_per_worker: fmt(k('startupTimeSum') / k('workersSpawned'), 1),
      env_sum: fmt(k('environment')), prepare_sum: fmt(k('prepare')), import_sum: fmt(k('import')), transform_sum: fmt(k('transform')), setup_sum: fmt(k('setup')), tests_sum: fmt(k('tests')),
      import_per_file: fmt(k('import') / 100, 1), tests_per_file: fmt(k('tests') / 100, 2), prepare_per_file: fmt(k('prepare') / 100, 2), env_per_file: fmt(k('environment') / 100, 2) })
  }
}
console.table(out.map(({ config, runs, wall_med, wall_min, wall_max, cpu_s_med, rss_MB_med, workers, startup_per_worker }) => ({ config, runs, wall_med, wall_min, wall_max, cpu_s_med, rss_MB_med, workers, startup_per_worker })))
console.table(out.map(({ config, startup_sum, env_sum, prepare_sum, import_sum, transform_sum, tests_sum, import_per_file, tests_per_file, prepare_per_file, env_per_file }) => ({ config, startup_sum, env_sum, prepare_sum, import_sum, transform_sum, tests_sum, import_per_file, tests_per_file, prepare_per_file, env_per_file })))
fs.writeFileSync('summary.json', JSON.stringify(out, null, 1))
