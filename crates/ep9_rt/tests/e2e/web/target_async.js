// What a listener gives back and throws: the promises of listeners that are objects or async functions, the order of
// the jobs, and the errors that end in 'uncaughtException'.
'use strict';
const log = [];
process.on('uncaughtException', (e, origin) => { log.push(`uncaught ${e?.message ?? e} ${origin}`); });
process.on('unhandledRejection', (e) => { log.push(`unhandled ${e?.message ?? e}`); });
const t = new EventTarget();
require('events').setMaxListeners(0, t);
const on = (type, l, o) => t.addEventListener(type, l, o);
on('a', () => { throw new Error('one'); });
on('a', { handleEvent() { throw new Error('two'); } });
on('a', { async handleEvent(e) { log.push(`three ${this !== undefined} ${e.type}`); throw new Error('three'); } });
on('a', async () => { throw new Error('four'); });
on('a', () => ({ then(ok, bad) { log.push(`then ${ok} ${typeof bad} ${bad.length}`); bad('five'); } }));
on('a', () => ({ get then() { log.push('get then'); throw new Error('six'); } }));
on('a', () => ({ then: 5 }));
on('a', () => 5);
on('a', { handleEvent: null });
on('a', { handleEvent: {} });
on('a', { get handleEvent() { log.push('get handleEvent'); return () => { log.push('called'); }; } });
let gone = { handleEvent() { log.push('never'); } };
on('a', gone);
gone.handleEvent = undefined;
on('a', { handleEvent(...a) { log.push(`arguments ${a.length} ${this === own}`); } });
const own = { handleEvent(...a) { log.push(`arguments ${a.length} ${this === own}`); } };
on('a', own);
Promise.resolve().then(() => log.push('job 1')).then(() => log.push('job 2')).then(() => log.push('job 3')).then(() => log.push('job 4'));
process.nextTick(() => log.push('tick'));
print(t.dispatchEvent(new Event('a')));
print(log.splice(0).join('\n'));
// (turns of the loop, not a time: node runs the ticks behind an uncaught error in the next turn)
const settle = (f, turns = 60) => { if (turns) setImmediate(settle, f, turns - 1); else f(); };
settle(() => {
  print(log.splice(0).join('\n'));
  // process.nextTick is read at the throw
  const { nextTick } = process;
  process.nextTick = function(f, ...a) { log.push(`nextTick ${typeof f} ${f.length} ${a.length}`); return nextTick.call(this, f, ...a); };
  on('b', () => { throw undefined; });
  on('b', () => { throw null; });
  print(t.dispatchEvent(new Event('b')));
  process.nextTick = nextTick;
  settle(() => { print(log.splice(0).join('\n')); });
});
// A thrower with a passive listener: the event is passive no more.
on('p', (e) => { throw new Error('passive'); }, { passive: true });
on('p', (e) => { e.preventDefault(); });
print(t.dispatchEvent(new Event('p', { cancelable: true })));
