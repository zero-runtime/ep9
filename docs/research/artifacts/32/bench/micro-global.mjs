// Global lookup cost: main realm vs contextified vm context vs DONT_CONTEXTIFY context.
import vm from 'node:vm'
const med = (a) => { a = [...a].sort((x, y) => x - y); const n = a.length; return n % 2 ? a[(n - 1) / 2] : (a[n / 2 - 1] + a[n / 2]) / 2 }
const code = `(function(){ let s = 0; for (let i = 0; i < 2e6; i++) { s += Math.abs(i - 1e6) + (typeof globalThis.foo === 'undefined' ? 1 : 0) } return s })`
const variants = {
  main: () => vm.runInThisContext(code),
  contextified: () => vm.runInContext(code, vm.createContext()),
  dontContextify: () => vm.runInContext(code, vm.createContext(vm.constants.DONT_CONTEXTIFY)),
}
for (const [name, mk] of Object.entries(variants)) {
  const fn = mk(); fn(); const xs = []
  for (let i = 0; i < 9; i++) { const t = performance.now(); fn(); xs.push(performance.now() - t) }
  const cx = []
  for (let i = 0; i < 30; i++) { const t = performance.now(); mk(); cx.push(performance.now() - t) }
  console.log(JSON.stringify({ name, loop2e6_med_ms: +med(xs).toFixed(2), min: +Math.min(...xs).toFixed(2), max: +Math.max(...xs).toFixed(2), createAndCompile_med_ms: +med(cx).toFixed(3) }))
}
