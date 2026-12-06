export default class HeapReporter {
  onTestRunEnd(mods) {
    const byW = new Map()
    for (const m of mods) { const d = m.diagnostic(); const k = d.concurrencyId; if (!byW.has(k)) byW.set(k, []); byW.get(k).push([m.task.result?.startTime || 0, d.heap]) }
    for (const [w, xs] of byW) { xs.sort((a, b) => a[0] - b[0]); const h = xs.map((x) => Math.round((x[1] || 0) / 1048576)); console.log(`pool slot ${w}: files=${h.length} heapMB first=${h[0]} last=${h.at(-1)} seq=${h.join(',')}`) }
  }
}
