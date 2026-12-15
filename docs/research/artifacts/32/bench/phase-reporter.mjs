// Sums Vitest per-file phase durations and the pool's worker startup counters.
import fs from 'node:fs'
export default class PhaseReporter {
  onInit(vitest) { this.vitest = vitest; this.t0 = performance.now() }
  onTestRunEnd(testModules, errors, reason) {
    const s = { files: 0, count: 0, failed: 0, env: 0, prepare: 0, setup: 0, setupFetch: 0, collect: 0, collectFetch: 0, run: 0, workerIds: new Set() }
    for (const m of testModules) {
      const t = m.task
      s.files++
      s.env += t.environmentLoad || 0
      s.prepare += t.prepareDuration || 0
      s.setup += t.setupDuration || 0
      s.setupFetch += t.setupFetchDuration || 0
      s.collect += t.collectDuration || 0
      s.collectFetch += t.collectFetchDuration || 0
      s.run += t.result?.duration || 0
      s.workerIds.add(t.workerId)
      for (const c of m.children.allTests()) { s.count++; if (c.result().state === 'failed') s.failed++ }
    }
    const st = this.vitest.state
    const out = {
      label: process.env.PHASE_LABEL || '',
      reason, errors: errors.length,
      files: s.files, testCount: s.count, failed: s.failed,
      // per-file sums, ms (summed across workers, not wall time)
      environment: s.env, prepare: s.prepare,
      setup: s.setup - s.setupFetch,
      import: s.collect - s.collectFetch,
      transform: s.setupFetch + s.collectFetch,
      tests: s.run,
      // pool counters (internal): spawn + bundle load + env setup per worker
      workersSpawned: st.workersSpawned, startupTimeSum: st.startupTime,
      distinctWorkerIds: s.workerIds.size,
      innerWall: performance.now() - this.t0,
    }
    fs.appendFileSync(process.env.PHASE_OUT || 'phases.jsonl', JSON.stringify(out) + '\n')
  }
}
