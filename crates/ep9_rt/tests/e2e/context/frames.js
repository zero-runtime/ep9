// Which callbacks `disable()` reaches: those that were made since the last change of the frame, as in node. And the context that
// a listener sees for an error of a microtask that changed it.
'use strict';
const { AsyncLocalStorage } = require('async_hooks');
const A = new AsyncLocalStorage(), B = new AsyncLocalStorage(), C = new AsyncLocalStorage({ defaultValue: 'c' });
const log = (what) => console.log(what, A.getStore(), B.getStore(), C.getStore());
const later = (what) => { process.nextTick(() => log(`${what} tick`)); Promise.resolve().then(() => log(`${what} job`)); setImmediate(() => log(`${what} immediate`)); };
A.run('a', () => {
  later('before a run,');
  B.run('b', () => later('in the run,'));
  later('behind the run,');
  A.disable();
  log('disabled');
});
A.run('a2', () => {
  later('before a throw,');
  try { B.run('b2', () => { throw 1; }); } catch { log('caught'); }
  A.disable();
});
A.run('a3', () => { later('no run,'); A.disable(); });
C.run('c4', () => { later('default,'); A.run('a4', () => 0); C.disable(); log('default, disabled'); });
process.on('uncaughtException', (e) => log(e));
A.run('m', () => queueMicrotask(() => { A.enterWith('changed'); B.enterWith('also'); throw 'error of a microtask'; }));
