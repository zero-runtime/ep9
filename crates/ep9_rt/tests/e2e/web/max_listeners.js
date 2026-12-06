// stderr: MaxListenersExceededWarning: Possible EventTarget memory leak detected. 11 foo listeners added to EventTarget. MaxListeners is 10. Use events.setMaxListeners() to increase limit
// stderr: (Use `node --trace-warnings ...` to show where the warning was created)
// The max-listeners warning of an EventTarget (map M4 W6 piece P2 EVT) and the
// AddEventListenerArgumentTypeWarning: process.emitWarning, the 'warning' event on the next
// tick, then node's default print on stderr. A bad argument of emitWarning: node's
// ERR_INVALID_ARG_TYPE (its "Received" text and its toString).
const { setMaxListeners } = require('events');
process.on('warning', (w) => print('warning', w.name, w.message, w.count, w.type, w.target === t || w.target === m));
const t = new EventTarget();
for (let i = 0; i < 11; i++) t.addEventListener('foo', () => {});
print('sync: 11 added');
for (let i = 0; i < 3; i++) t.addEventListener('foo', () => {});
t.addEventListener('foo', null);
t.addEventListener('foo', undefined);
class Mine extends EventTarget {}
const m = new Mine();
setMaxListeners(1, m);
m.addEventListener('a', () => {});
m.addEventListener('a', () => {}, { once: true });
const z = new EventTarget();
setMaxListeners(0, z);
for (let i = 0; i < 20; i++) z.addEventListener('z', () => {});
process.emitWarning('plain text');
process.emitWarning('typed', 'MyWarning', 'MY_CODE');
process.emitWarning('with detail', { type: 'T', code: 'C', detail: 'more text' });
const bad = [
  [1, undefined],
  ['x', 1],
  [],
  [1n],
  [-0],
  [Object.create(null)],
  [{ __proto__: null, a: 1 }],
  ['x', 1n],
  ['x', { code: -0 }],
  ['x', 'T', Object.create(null)],
];
for (const args of bad) {
  try {
    process.emitWarning(...args);
  } catch (e) {
    print(e.code, e.message, String(e) === `TypeError [${e.code}]: ${e.message}`);
  }
}
print('listeners', process.listenerCount('warning'));
print('main ends');
