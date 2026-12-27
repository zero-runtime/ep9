// stress-every: 300
// All of these wait when the main thread comes back to its loop: a word of a worker and its end, a message for a
// port that is older than the worker, the output and the end of a child. All come before the next immediate.
const { Worker } = require('worker_threads');
const { spawn } = require('child_process');

const log = [];
const { port1, port2 } = new MessageChannel();
port1.on('message', () => log.push('port'));
const node = /ep9(\.exe)?$/.test(process.execPath) ? ['run', '-e'] : ['-e'];
const c = spawn(process.execPath, [...node, "console.log('up'); process.stdin.on('data', () => console.log('bye'));"]);
let up = 2;
// (a quiet pass of the loop first: what the system gave in the last pass keeps its place in front)
const ready = () => { if (--up === 0) setTimeout(() => setImmediate(busy), 200); };
c.stdout.on('data', (t) => (String(t).trim() === 'up' ? ready() : log.push(`child: ${String(t).trim()}`)));
c.on('exit', () => log.push('end of the child'));
const go = new Int32Array(new SharedArrayBuffer(8));
const w = new Worker(`const { parentPort, workerData: go } = require('worker_threads');
  parentPort.postMessage('up'); Atomics.wait(go, 0, 0); parentPort.postMessage('word');
  process.on('exit', () => { Atomics.store(go, 1, 1); Atomics.notify(go, 1); });`, { eval: true, workerData: go });
w.on('message', (m) => (m === 'up' ? ready() : log.push('worker: word'))).on('exit', () => log.push('end of the worker'));

function busy() {
  const sleep = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
  Atomics.store(go, 0, 1);
  Atomics.notify(go, 0);
  Atomics.wait(go, 1, 0);
  sleep(500);
  port2.postMessage(1);
  // (not stdin.end(): node closes the pipe in the next pass of its loop, ep9 at once)
  c.stdin.write('x');
  sleep(1500);
  c.kill();
  // (on a busy Windows machine the end of a process is known later: after 500 ms node misses it too)
  sleep(process.platform === 'win32' ? 5000 : 500);
  setImmediate(() => {
    log.push('immediate');
    port1.close();
  });
}
process.on('exit', () => console.log(log.join('\n')));
