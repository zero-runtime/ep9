// node: 24.22.1
// stress-every: 50
// worker_threads.locks: requests of this thread and of workers, their order, steal, ifAvailable, a signal, an end of
// a worker that holds one.
const wt = require('worker_threads');
const { Worker, locks, isMainThread, parentPort, workerData } = wt;
const turn = () => new Promise((ok) => setImmediate(() => setImmediate(ok)));
const say = (n, p) => p.then((v) => console.log(n, 'ok', v), (e) => console.log(n, 'no', e?.name, e?.code, e?.message));
const list = (l) => l.map((x) => `${x.name} ${x.mode}`).sort();
if (!isMainThread) {
  const { kind, sab } = workerData;
  const n = new Int32Array(sab);
  if (kind === 'count') {
    // (a request that waits does not hold the loop)
    const keep = setInterval(() => {}, 1e6);
    (async () => {
      for (let i = 0; i < 10; i++) {
        await locks.request('count', async () => {
          const v = n[0];
          await turn();
          n[0] = v + 1;
        });
      }
      clearInterval(keep);
    })();
  } else {
    // (it holds the lock until the parent says go, or until its end)
    locks.request('held', () =>
      new Promise((ok) => {
        parentPort.postMessage('has');
        parentPort.on('message', (how) => how === 'exit' ? process.exit() : parentPort.close(ok('given')));
      }));
  }
  return;
}
// (the exports of a program can be replaced)
wt.setEnvironmentData = null;
const worker = (kind, sab = new SharedArrayBuffer(4)) => new Worker(__filename, { workerData: { kind, sab } });
const on = (w, e) => new Promise((ok) => w.once(e, ok));
const keep = setInterval(() => {}, 1e6);
(async () => {
  for (
    const a of [
      [],
      ['a'],
      ['a', 1],
      [null, () => 1],
      ['-a', () => 1],
      ['a', { mode: 'x' }, () => 1],
      ['a', { steal: true, ifAvailable: true }, () => 1],
      ['a', { mode: 'shared', steal: true }, () => 1],
      ['a', { signal: 1 }, () => 1],
      ['a', { signal: AbortSignal.abort('why') }, () => 1],
      ['a', { signal: new AbortController().signal, steal: true }, () => 1],
      ['a', null, () => 1],
      ['a', undefined, () => 1],
      ['', () => 1],
    ]
  ) {
    await say(JSON.stringify(a), locks.request(...a));
  }
  await say('lock', locks.request('a', (lock) => `${lock.name} ${lock.mode} ${Object.prototype.toString.call(lock)}`));
  await say(
    'rejects',
    locks.request('a', async () => {
      throw new TypeError('later');
    }),
  );
  // the order: two readers at a time, a writer behind them, a reader behind the writer
  const seen = [];
  const open = [];
  const hold = (n, mode) =>
    locks.request('q', { mode }, () => {
      seen.push(n);
      return new Promise((ok) => open.push(ok));
    });
  const all = [hold('r1', 'shared'), hold('r2', 'shared'), hold('w', 'exclusive'), hold('r3', 'shared')];
  await turn();
  const { held, pending } = await locks.query();
  console.log(seen.join(), list(held), list(pending), held[0].clientId === held[1].clientId);
  await say('not free', locks.request('q', { ifAvailable: true }, (lock) => lock));
  await say(
    'shared, a writer waits',
    locks.request('q', { ifAvailable: true, mode: 'shared' }, (lock) => lock === null),
  );
  while (open.length) {
    open.shift()();
    await turn();
  }
  await Promise.all(all);
  console.log(seen.join());
  // steal
  const old = locks.request('s', () => new Promise(() => {}));
  const end = say('stolen', old);
  await turn();
  await say('thief', locks.request('s', { steal: true }, () => 'mine'));
  await end;
  // a signal while it waits
  const ac = new AbortController();
  let give;
  const first = locks.request('x', () =>
    new Promise((ok) => {
      give = ok;
    }));
  const second = say('signal', locks.request('x', { signal: ac.signal }, () => 'never'));
  await turn();
  ac.abort();
  await second;
  give(1);
  await say('first', first);
  console.log(list((await locks.query()).pending));
  // workers
  const sab = new SharedArrayBuffer(4);
  await Promise.all([1, 2, 3].map(() => on(worker('count', sab), 'exit')));
  console.log('count', new Int32Array(sab)[0]);
  for (const how of ['go', 'exit', 'terminate']) {
    const w = worker('hold');
    await on(w, 'message');
    const mine = say(how, locks.request('held', () => 'after the worker'));
    await turn();
    console.log(list((await locks.query()).held), list((await locks.query()).pending));
    if (how === 'terminate') w.terminate();
    else w.postMessage(how);
    if (how !== 'go') {
      await on(w, 'exit');
      // (node looks at the requests that wait when the next one comes)
      await locks.request('another', () => 0);
    }
    await mine;
  }
  console.log(await locks.query());
  // (node holds such a lock to its end)
  await say(
    'throws',
    locks.request('a', () => {
      throw new RangeError('in it');
    }),
  );
  clearInterval(keep);
})();
