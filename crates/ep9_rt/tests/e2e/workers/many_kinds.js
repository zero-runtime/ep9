// node: 24.22.1
// stress-every: 100
// Many workers at a time, and each kind of end.
const wt = require('worker_threads');
const { Worker, MessageChannel, isMainThread, parentPort, workerData, threadId, BroadcastChannel, locks } = wt;
const assert = require('assert');
if (!isMainThread) {
  const d = workerData;
  if (d.kind === 'echo') {
    parentPort.on('message', (m) => {
      parentPort.postMessage(m);
      if (m === 'end') parentPort.close();
    });
  } else if (d.kind === 'spin') {
    parentPort.postMessage('up');
    for (;;);
  } else if (d.kind === 'throw') {
    setTimeout(() => {
      throw new RangeError('late');
    }, 1);
  } else if (d.kind === 'exit') process.exit(d.code);
  else if (d.kind === 'reject') Promise.reject(new Error('rej'));
  else if (d.kind === 'nested') {
    const w = new Worker(__filename, { workerData: { kind: 'exit', code: d.code } });
    w.on('exit', (c) => {
      parentPort.postMessage(c);
    });
  } else if (d.kind === 'bc') {
    const b = new BroadcastChannel('q');
    b.onmessage = (e) => {
      parentPort.postMessage(e.data + threadId * 0);
      b.close();
    };
    parentPort.postMessage('ready');
  }
  return;
}
const on = (w, e) => new Promise((ok) => w.once(e, (...a) => ok(a)));
const log = (...a) => console.log(...a);
(async () => {
  {
    const ws = Array.from({ length: 12 }, () => new Worker(__filename, { workerData: { kind: 'echo' } }));
    const r = await Promise.all(ws.map(async (w, i) => {
      let n = 0;
      w.on('message', () => n++);
      for (let k = 0; k < 20; k++) w.postMessage(i * k);
      w.postMessage('end');
      const [c] = await on(w, 'exit');
      return n * 10 + c;
    }));
    log(new Set(r));
  }
  {
    const ws = Array.from({ length: 4 }, () => new Worker(__filename, { workerData: { kind: 'spin' } }));
    await Promise.all(ws.map((w) => on(w, 'message')));
    log(await Promise.all(ws.map((w) => w.terminate())), ws.map((w) => w.threadId));
  }
  for (const kind of ['throw', 'exit', 'reject', 'nested']) {
    const w = new Worker(__filename, { workerData: { kind, code: 7 } });
    const ev = [];
    for (const e of ['error', 'message', 'exit', 'online']) w.on(e, (x) => ev.push(e + (x?.message ?? x ?? '')));
    await on(w, 'exit').catch(() => {});
    await new Promise((ok) => setTimeout(ok, 20));
    log(kind, ev.join());
  }
  {
    const ws = Array.from({ length: 5 }, () => new Worker(__filename, { workerData: { kind: 'bc' } }));
    const ends = Promise.all(ws.map((w) => on(w, 'exit')));
    await Promise.all(ws.map((w) => on(w, 'message')));
    const b = new BroadcastChannel('q');
    const got = Promise.all(ws.map((w) => on(w, 'message')));
    b.postMessage('all');
    log((await got).flat());
    await ends;
    b.close();
  }
  {
    const w = new Worker('setInterval(()=>{},1000)', { eval: true });
    await on(w, 'online');
    const u = w.performance.eventLoopUtilization();
    log(Object.keys(u));
    const t = w.terminate();
    const t2 = w.terminate();
    log(await t, await t2, await w.terminate());
  }
})();
