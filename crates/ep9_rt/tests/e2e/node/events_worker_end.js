// stress-every: 64
// A list of listeners has no limit when a program puts it there, nor has the list `close` of `events.on`: a worker
// that is in a loop over it still ends.
const { Worker, isMainThread, parentPort, workerData } = require('worker_threads');
const EventEmitter = require('events');
const f = function() {};
const ops = {
  listenerCount: (e) => e.listenerCount('a', f),
  off: (e) => e.off('a', f),
  spliceHuge: (e) => {
    let n = 0;
    e._events.a = new Proxy({}, {
      get(_t, k) {
        if (k === 'length') return ++n === 1 ? 1e20 : 2e20;
        if (k === '100000000000000000000') return f;
        return undefined;
      },
      set() { return true; },
    });
    e.off('a', f);
  },
  // (native members: no call in this loop asks for an interrupt)
  close: () => EventEmitter.on({ on: Math.abs, removeListener: Math.abs }, 'b', { close: { length: 2 ** 40 } }),
};
if (isMainThread) {
  (async () => {
    for (const name of Object.keys(ops)) {
      const w = new Worker(__filename, { workerData: name });
      const said = await EventEmitter.once(w, 'message');
      // (if the loop does not hear of it, this program never ends)
      console.log(name, said, await w.terminate());
    }
  })();
} else {
  const e = new EventEmitter();
  e.on('a', f).on('a', f);
  e._events.a = 'x'.repeat(2 ** 29 - 24);
  parentPort.postMessage('start');
  for (;;) ops[workerData](e);
}
