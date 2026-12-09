// Engine-level floor costs of the three isolation units Vitest uses.
import { spawnSync, fork } from 'node:child_process'
import { Worker } from 'node:worker_threads'
import vm from 'node:vm'
import { createRequire } from 'node:module'
const R = 15
const med = (a) => { a = [...a].sort((x, y) => x - y); const n = a.length; return n % 2 ? a[(n - 1) / 2] : (a[n / 2 - 1] + a[n / 2]) / 2 }
const stat = (name, xs) => console.log(JSON.stringify({ name, n: xs.length, med: +med(xs).toFixed(2), min: +Math.min(...xs).toFixed(2), max: +Math.max(...xs).toFixed(2) }))
// 1. process: spawn `node -e 0` and wait for exit
{ const xs = []; for (let i = 0; i < R; i++) { const t = performance.now(); spawnSync(process.execPath, ['-e', '0']); xs.push(performance.now() - t) } stat('spawn node -e 0 (until exit)', xs) }
// 2. fork + IPC round trip (what forks pool does before first message)
{ const xs = []; for (let i = 0; i < R; i++) { const t = performance.now(); await new Promise((res) => { const c = fork('-e', [], { execArgv: ['-e', 'process.on("message",m=>{process.send(m);process.exit(0)})'], stdio: 'ignore' }); c.on('message', () => { xs.push(performance.now() - t) }); c.on('exit', res); c.send(1) }) } stat('fork + first IPC reply', xs) }
// 3. worker thread: new Worker -> first message, then terminate
{ const xs = [], ts = []; for (let i = 0; i < R; i++) { const t = performance.now(); const w = new Worker('require("node:worker_threads").parentPort.postMessage(1)', { eval: true }); await new Promise((r) => w.once('message', r)); xs.push(performance.now() - t); const t2 = performance.now(); await w.terminate(); ts.push(performance.now() - t2) } stat('new Worker -> first message', xs); stat('worker.terminate()', ts) }
// 4. vm context: empty createContext, and createContext + copying ~150 node globals as lazy getters (like vitest node env)
{ const xs = []; for (let i = 0; i < R * 4; i++) { const t = performance.now(); const c = vm.createContext(); vm.runInContext('1', c); xs.push(performance.now() - t) } stat('vm.createContext()+run', xs) }
// 5. cold dependency graph in this process (first import), then in fresh vm contexts via vm.Script/SourceTextModule is not reproduced here;
//    measure plain process cost: node -e "import deps" until exit, minus spawn floor
const deps = `await import('zod'); await import('date-fns'); await import('yaml'); await import('semver')`
{ const xs = []; for (let i = 0; i < 9; i++) { const t = performance.now(); const p = spawnSync(process.execPath, ['--input-type=module', '-e', deps], { cwd: process.cwd() }); if (p.status) throw new Error(p.stderr + ''); xs.push(performance.now() - t) } stat('spawn node + import zod,date-fns,yaml,semver (until exit)', xs) }
{ const xs = []; for (let i = 0; i < 9; i++) { const t = performance.now(); const p = spawnSync(process.execPath, ['--input-type=module', '-e', `const t=performance.now();${deps};console.log(performance.now()-t)`], { cwd: process.cwd(), encoding: 'utf8' }); xs.push(Number(p.stdout)) } stat('in-process time of first import of the 4 deps (cold isolate)', xs) }
