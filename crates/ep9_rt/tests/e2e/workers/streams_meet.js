// stress-every: 20
// Where the streams of a worker, of a child process and of `stream.compose` meet: a child of a worker, its output
// through the worker's stdout to another child, and a worker that forks.
// node: 24.22.1
'use strict';
const { Worker, isMainThread, parentPort, workerData } = require('worker_threads');
const { spawn, fork } = require('child_process'), { compose, pipeline, Transform } = require('stream'), { once } = require('events');
const text = async (s) => { let out = ''; for await (const c of s) out += c; return out; };
const SAY = "process.stdin.on('data', (d) => process.stdout.write(String(d).toUpperCase())).on('end', () => process.stdout.write('|end'))";
const up = () => spawn(process.execPath, ['-e', SAY], { stdio: ['pipe', 'pipe', 'inherit'] });
if (!isMainThread) {
  (async () => {
    if (workerData === 'pipe') {
      // stdin of the worker ─► a child ─► stdout of the worker
      const child = up();
      process.stdin.pipe(child.stdin);
      child.stdout.pipe(process.stdout);
      const [code] = await once(child, 'close');
      parentPort.postMessage(['child closed', code]);
      console.error('on stderr %o', { a: 1 });
    } else {
      const child = fork(__filename, ['child'], { execArgv: [], stdio: ['ignore', 'pipe', 'inherit', 'ipc'] });
      const got = text(child.stdout);
      child.on('message', (m) => { parentPort.postMessage(m); child.send({ done: true }); });
      const [code] = await once(child, 'close');
      parentPort.postMessage(['fork closed', code, await got]);
    }
  })();
} else if (process.argv[2] === 'child') {
  process.send({ from: 'child', map: 'x'.repeat(5) });
  process.on('message', (m) => { process.stdout.write('told ' + JSON.stringify(m), () => process.disconnect()); });
} else {
  (async () => {
    {
      const w = new Worker(__filename, { stdin: true, stdout: true, stderr: true, workerData: 'pipe' });
      const messages = []; w.on('message', (m) => messages.push(m));
      const swap = new Transform({ transform(c, e, done) { done(null, String(c).replaceAll('O', '0')); } });
      const out = text(compose(w.stdout, swap)), err = text(w.stderr);
      w.stdin.write('one two '); w.stdin.end('three four');
      const [code] = await once(w, 'exit');
      print(code, JSON.stringify(messages), await out, '|', (await err).trim());
    }
    {
      const w = new Worker(__filename, { workerData: 'fork' }); const messages = [];
      w.on('message', (m) => messages.push(m)); await once(w, 'exit');
      print(JSON.stringify(messages));
    }
    {
      // (a child behind a child, with a generator between them)
      const a = up(), b = up();
      const all = text(b.stdout);
      await new Promise((ok, no) => pipeline(a.stdout, async function* (s) { for await (const c of s) yield String(c).toLowerCase(); }, b.stdin, (e) => e ? no(e) : ok())
        && a.stdin.end('last'));
      print(await all);
    }
  })();
}
