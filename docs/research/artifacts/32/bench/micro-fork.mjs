import { fork } from 'node:child_process'
const med = (a) => { a = [...a].sort((x, y) => x - y); const n = a.length; return n % 2 ? a[(n - 1) / 2] : (a[n / 2 - 1] + a[n / 2]) / 2 }
const xs = []
for (let i = 0; i < 15; i++) {
  const t = performance.now()
  await new Promise((res) => { const c = fork(new URL('./child-echo.cjs', import.meta.url), [], { stdio: 'ignore', serialization: 'advanced' }); c.on('message', () => xs.push(performance.now() - t)); c.on('exit', res); c.send(1) })
}
console.log(JSON.stringify({ name: 'fork(advanced IPC) -> first reply', n: xs.length, med: +med(xs).toFixed(2), min: +Math.min(...xs).toFixed(2), max: +Math.max(...xs).toFixed(2) }))
