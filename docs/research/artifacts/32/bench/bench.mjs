// Runs each Vitest config 1 warm-up + N measured times, sequentially.
// Records external wall time, user+sys CPU (/usr/bin/time -l), and reporter phases.
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
const N = Number(process.env.RUNS || 5)
const out = process.argv[2]
const only = process.argv[3] ? new Set(process.argv[3].split(',')) : null
const base = ['node_modules/vitest/vitest.mjs', 'run', '--maxWorkers=4', '--reporter=./phase-reporter.mjs']
const configs = {
  'forks-iso': ['--pool=forks'],
  'forks-noiso': ['--pool=forks', '--no-isolate'],
  'threads-iso': ['--pool=threads'],
  'threads-noiso': ['--pool=threads', '--no-isolate'],
  'vmThreads': ['--pool=vmThreads'],
  'vmForks': ['--pool=vmForks'],
  'forks-iso-ncc': ['--pool=forks'],
  'threads-iso-ncc': ['--pool=threads'],
  'hd-forks-iso': ['--pool=forks', '--environment=happy-dom'],
  'hd-forks-noiso': ['--pool=forks', '--no-isolate', '--environment=happy-dom'],
  'hd-threads-iso': ['--pool=threads', '--environment=happy-dom'],
  'hd-threads-noiso': ['--pool=threads', '--no-isolate', '--environment=happy-dom'],
  'hd-vmThreads': ['--pool=vmThreads', '--environment=happy-dom'],
  'hd-vmForks': ['--pool=vmForks', '--environment=happy-dom'],
}
for (const [name, args] of Object.entries(configs)) {
  if (only && !only.has(name)) continue
  const env = { ...process.env, PHASE_OUT: out, CI: '1' }
  delete env.NODE_COMPILE_CACHE
  if (name.endsWith('-ncc')) env.NODE_COMPILE_CACHE = 'node_modules/.cache/ncc'
  for (let r = 0; r <= N; r++) {
    env.PHASE_LABEL = `${name}#${r === 0 ? 'warm' : r}`
    const t0 = performance.now()
    const p = spawnSync('/usr/bin/time', ['-l', process.execPath, ...base, ...args], { env, encoding: 'utf8', timeout: 60000 })
    const wall = performance.now() - t0
    const m = (re) => Number((p.stderr.match(re) || [])[1])
    const rec = { label: env.PHASE_LABEL, status: p.status, wall, real: m(/([\d.]+) real/), user: m(/([\d.]+) user/), sys: m(/([\d.]+) sys/), maxrssMB: m(/(\d+)\s+maximum resident set size/) / 1048576 }
    fs.appendFileSync(out.replace('.jsonl', '.time.jsonl'), JSON.stringify(rec) + '\n')
    if (p.status !== 0) console.log(name, 'FAILED', p.stdout.slice(-2000), p.stderr.slice(-2000))
    console.log(JSON.stringify(rec))
  }
}
