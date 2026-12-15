// Per-context cost of node:vm on the running engine: context creation, compile of
// the same source in many contexts (does the engine share compiled code across
// contexts?), and evaluation. Usage: node|bun vm-cache.cjs [kbytes]
'use strict'
const vm = require('node:vm')
const KB = Number(process.argv[2] || 1000)
// Synthetic module: many small functions + top-level work (like a library's init).
let src = '"use strict";\nconst out = {};\n'
let i = 0
while (src.length < KB * 1024) {
  src += `function f${i}(a, b) { const o = { x: a, y: b, k: "${'k' + i}" }; let s = 0; for (let j = 0; j < 4; j++) s += o.x * j + (o.y | 0); return s + ${i}; }\n` +
         `out.f${i} = f${i}; out.v${i} = { id: ${i}, tags: ["a${i}", "b"], fn: f${i} };\n`
  i++
}
src += 'globalThis.__lib = out;\n'
const N = 50, REPS = 7
const now = () => Number(process.hrtime.bigint()) / 1e6
function med(xs) { const s = [...xs].sort((a, b) => a - b); return s[s.length >> 1] }
function bench(name, fn) {
  const per = []
  fn(1) // warm the code paths once
  for (let r = 0; r < REPS; r++) { const t0 = now(); fn(N); per.push((now() - t0) / N) }
  const s = [...per].sort((a, b) => a - b)
  console.log(`${name.padEnd(58)} per op ms: median ${med(per).toFixed(3)}  min ${s[0].toFixed(3)}  max ${s[s.length - 1].toFixed(3)}`)
}
console.log(`engine: ${process.versions.bun ? 'bun ' + process.versions.bun : 'node ' + process.version} (v8 ${process.versions.v8 || '-'}), source ${(src.length / 1024).toFixed(0)} KB, ${i} fns, N=${N}, reps=${REPS}`)
bench('createContext only', n => { for (let k = 0; k < n; k++) vm.createContext({}) })
const shared = new vm.Script(src, { filename: 'lib.js' })
bench('one Script, runInContext in a new context', n => { for (let k = 0; k < n; k++) shared.runInContext(vm.createContext({})) })
let salt = 0
bench('new Script(same src) + run, new context', n => { for (let k = 0; k < n; k++) new vm.Script(src, { filename: 'lib.js' }).runInContext(vm.createContext({})) })
bench('new Script(unique src) + run, new context', n => { for (let k = 0; k < n; k++) new vm.Script(src + `//${salt++}`, { filename: 'lib.js' }).runInContext(vm.createContext({})) })
const wrap = (s) => s // compileFunction body
bench('compileFunction(same src), new context', n => { for (let k = 0; k < n; k++) { const c = vm.createContext({}); vm.compileFunction(src, [], { filename: 'lib.js', parsingContext: c })() } })
bench('compileFunction(same src) + importModuleDynamically fn', n => { for (let k = 0; k < n; k++) { const c = vm.createContext({}); vm.compileFunction(src, [], { filename: 'lib.js', parsingContext: c, importModuleDynamically: async () => { throw new Error('x') } })() } })
bench('compileFunction(unique src), new context', n => { for (let k = 0; k < n; k++) { const c = vm.createContext({}); vm.compileFunction(src + `//${salt++}`, [], { filename: 'lib.js', parsingContext: c })() } })
bench('compileFunction(unique src) + importModuleDynamically fn', n => { for (let k = 0; k < n; k++) { const c = vm.createContext({}); vm.compileFunction(src + `//${salt++}`, [], { filename: 'lib.js', parsingContext: c, importModuleDynamically: async () => { throw new Error('x') } })() } })
const fnMain = vm.compileFunction(src, [], { filename: 'lib.js' })
bench('same fn re-run in one context (warm, no new realm)', n => { for (let k = 0; k < n; k++) fnMain() })
const fnCtx = vm.compileFunction(src, [], { filename: 'lib.js', parsingContext: vm.createContext({}) })
bench('same fn re-run in one vm context (warm)', n => { for (let k = 0; k < n; k++) fnCtx() })
