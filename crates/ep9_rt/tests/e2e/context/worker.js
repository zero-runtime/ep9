// stress-every: 1500
// A worker has its own contexts, hooks and ids: nothing of the thread that starts it is seen in it.
'use strict';
const { AsyncLocalStorage, createHook, executionAsyncId } = require('async_hooks');
const { Worker, isMainThread, parentPort, workerData } = require('worker_threads');
const A = new AsyncLocalStorage();
let inits = 0;

if (isMainThread) {
  const hook = createHook({ init() { inits++; } });
  A.run('main', () => {
    hook.enable();
    const w = new Worker(__filename, { workerData: 'from main' });
    w.on('message', (m) => {
      console.log('message', m, A.getStore());
      if (m.startsWith('timer')) w.postMessage('now throw');
    });
    w.on('error', (e) => console.log('error', e.message, A.getStore()));
    w.on('exit', (code) => {
      console.log('exit', code, A.getStore(), inits > 0);
      hook.disable();
      // A worker that is stopped in a context, in the middle of a loop.
      A.run('second', () => {
        const end = new Worker("const { AsyncLocalStorage } = require('async_hooks'); new AsyncLocalStorage().run(1, async () => { await 1; require('worker_threads').parentPort.postMessage(1); while (true); });", { eval: true });
        end.once('message', () => end.terminate().then((c) => console.log('terminated', c, A.getStore())));
      });
    });
  });
} else {
  const say = (...a) => parentPort.postMessage(a.join(' '));
  say(workerData, A.getStore(), inits, executionAsyncId() > 0);
  A.run('worker', async () => {
    await 1;
    say('await', A.getStore(), inits);
    setTimeout(() => {
      say('timer', A.getStore());
      // (messages and errors have two ways to the main thread: which one is first is not fixed)
      parentPort.once('message', () => {
        A.enterWith('thrower');
        throw new Error('end');
      });
    }, 1);
  });
}
