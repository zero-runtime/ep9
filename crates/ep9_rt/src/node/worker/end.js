// The events of a worker that ends at once, with the tick (^) and the promise job (~) that each one queues.
// In ep9 the parent is busy until the worker has ended, for SPIN ms more, so all of it waits when the loop looks; the
// test says to the loop that this is not long, however slow the machine is.
// node 24.22.1 prints the same with SPIN = 0 on a machine with nothing else to do: a parent that is busy for more
// than 1 ms gets the last events in one callback there.
'use strict';
(async () => {
  const { Worker, MessageChannel } = require('worker_threads');
  const ms = globalThis.SPIN ?? 20;
  const spin = () => { const end = performance.now() + ms; while (performance.now() < end); };
  const head = `const { parentPort: p, workerData: d } = require('worker_threads');
    const ready = () => { Atomics.store(d.go, 1, 1); Atomics.notify(d.go, 1); };
    process.on('exit', ready); Atomics.wait(d.go, 0, 0);`;
  let log;
  const note = (x) => {
    log.push(x);
    process.nextTick(() => log.push(`^${x}`));
    Promise.resolve().then(() => log.push(`~${x}`));
  };
  process.on('uncaughtException', (e) => note(`caught ${e.message}`));

  const show = async (name, code, { on = note, after, port } = {}) => {
    log = [];
    const go = new Int32Array(new SharedArrayBuffer(8));
    const w = new Worker(`${head} ${code}`, { eval: true, workerData: { go, port }, transferList: port ? [port] : [] });
    w.on('message', on);
    w.on('error', (e) => note(e.message));
    w.on('exit', (code) => note(`exit ${code}`));
    w.on('online', () => {
      note('online');
      // (behind the pass of the loop that runs now)
      setImmediate(() => {
        Atomics.store(go, 0, 1);
        Atomics.notify(go, 0);
        if (ms) Atomics.wait(go, 1, 0);
        spin();
        after?.(w);
      });
    });
    await new Promise((resolve) => w.once('exit', () => setTimeout(resolve, 5)));
    console.log(`${name}: ${log.join(' ')}`);
  };
  const all = "for (const x of ['a', 'b', 'c']) p.postMessage(x);";
  await show('messages', all);
  await show('nothing', '');
  await show('an error', `${all} throw new Error('E');`);
  await show('process.exit', `${all} process.exit(5);`);
  await show('a listener that throws', all, { on: (m) => { note(m); if (m === 'a') throw new Error('T'); } });
  await show('each listener throws', `${all} throw new Error('E');`, { on: (m) => { note(m); throw new Error(`T${m}`); } });
  const stop = (w) => { w.terminate().then(() => note('ended')); spin(); };
  await show('terminate', `${all} ready(); for (;;);`, { after: ms ? stop : (w) => setTimeout(stop, 20, w) });
  const { port1, port2 } = new MessageChannel();
  port1.on('message', note).on('close', () => note('close'));
  await show('another port', `d.port.postMessage(1); ${all} d.port.postMessage(2);`, { port: port2 });

  // The promise that waits for a message goes on before the end comes.
  for (let i = 0; i < 10; i++) {
    const w = new Worker("require('worker_threads').parentPort.postMessage(1)", { eval: true });
    await new Promise((resolve) => w.once('message', resolve));
    await new Promise((resolve) => w.once('exit', resolve));
  }
  console.log('no end is lost');
})();
