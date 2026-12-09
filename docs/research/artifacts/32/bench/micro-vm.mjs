// Load the date-fns ESM graph (~250 modules) into fresh vm contexts, like the vm pools do.
import vm from 'node:vm'
import fs from 'node:fs'
import { fileURLToPath } from 'node:url'
const med = (a) => { a = [...a].sort((x, y) => x - y); const n = a.length; return n % 2 ? a[(n - 1) / 2] : (a[n / 2 - 1] + a[n / 2]) / 2 }
const entry = import.meta.resolve('date-fns')
const src = new Map(), cache = new Map()
const read = (u) => { let s = src.get(u); if (s == null) { s = fs.readFileSync(fileURLToPath(u), 'utf8'); src.set(u, s) } return s }
async function loadGraph(useCache) {
  const context = vm.createContext({})
  const mods = new Map()
  let count = 0
  const get = (u) => {
    let m = mods.get(u); if (m) return m
    const code = read(u)
    const cachedData = useCache ? cache.get(u) : undefined
    m = new vm.SourceTextModule(code, { identifier: u, context, cachedData })
    if (useCache && !cachedData) cache.set(u, m.createCachedData())
    mods.set(u, m); count++
    return m
  }
  const root = get(entry)
  await root.link((spec, ref) => get(new URL(spec, ref.identifier).href))
  await root.evaluate()
  // call one function so it is not dead
  const ns = root.namespace
  ns.format(ns.addDays(new Date(2026, 0, 1), 3), 'yyyy-MM-dd')
  return count
}
const t0 = performance.now(); const n = await loadGraph(true); const first = performance.now() - t0
const noCache = [], withCache = []
for (let i = 0; i < 15; i++) { const t = performance.now(); await loadGraph(false); noCache.push(performance.now() - t) }
for (let i = 0; i < 15; i++) { const t = performance.now(); await loadGraph(true); withCache.push(performance.now() - t) }
const s = (name, xs) => console.log(JSON.stringify({ name, n: xs.length, med: +med(xs).toFixed(2), min: +Math.min(...xs).toFixed(2), max: +Math.max(...xs).toFixed(2) }))
console.log(JSON.stringify({ name: 'date-fns modules', count: n, firstContextMs: +first.toFixed(2) }))
s('fresh context, compile from source (V8 isolate compilation cache on)', noCache)
s('fresh context, SourceTextModule cachedData', withCache)
// native import in this process, first time (cold for ESM loader but modules compiled by vm above may hit V8's isolate cache)
const t1 = performance.now(); await import('date-fns'); console.log(JSON.stringify({ name: 'native import date-fns after vm runs', ms: +(performance.now() - t1).toFixed(2) }))
const t2 = performance.now(); await import('date-fns'); console.log(JSON.stringify({ name: 'native import date-fns again (module map hit)', ms: +(performance.now() - t2).toFixed(3) }))
