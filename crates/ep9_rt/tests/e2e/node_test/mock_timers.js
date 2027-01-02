// stress-every: 7
'use strict';
// `mock.timers`: timers, promises, signals and dates whose time only the program moves.
const { mock } = require('node:test');
const timersPromises = require('node:timers/promises');
const { inspect } = require('node:util');

const { timers } = mock;
const log = [];
const told = () => { print(log.join(' ')); log.length = 0; };
const fails = (f) => { try { f(); print('no error'); } catch (e) { print(e.name, e.code, e.message); } };

// The objects, and the order.
timers.enable({ now: 1000 });
const first = setTimeout(() => log.push('first'), 10, 1, 2);
const every = setInterval((x) => log.push(x), 4, 'every');
const soon = setImmediate(() => log.push('soon'));
for (const timer of [first, every, soon]) print(inspect(timer));
print(first.hasRef(), first.ref() === first, first.unref() === first, first.refresh() === first, Object.keys(first));
timers.tick(3);
told();
print(Date.now(), new Date().toISOString(), new Date() instanceof Date, Date.isMock, Date.length);
timers.tick(10);
told();
print(inspect(every));
clearInterval(every);
print(inspect(every));
timers.tick(100);
told();

// Delays of every form: the heap gives them by the time and the number.
for (const ms of [5, 3, 9, 1, 7, 3, 5, 1, 0, -1, undefined, NaN, '4', 2 ** 31, 2.5]) setTimeout(() => log.push(ms), ms);
timers.tick(4);
told();
timers.runAll();
told();
timers.reset();

// A callback that clears itself, makes another one, and puts the clock back.
timers.enable();
const own = setTimeout(() => {
  log.push('own');
  clearTimeout(own);
  setTimeout(() => log.push('nested'), 0);
}, 1);
const five = setInterval(() => {
  log.push('i');
  if (log.length > 6) clearInterval(five);
}, 1);
timers.tick(20);
told();
setTimeout(() => { timers.reset(); log.push('reset'); }, 1);
setTimeout(() => log.push('never'), 2);
timers.tick(5);
told();

// Many, in an order of their own.
timers.enable({ apis: ['setTimeout'] });
let sum = 0;
let before = -1;
let inOrder = true;
for (let i = 0; i < 200; i++) {
  const ms = (i * 73) % 101;
  const timer = setTimeout(() => { inOrder &&= before <= ms; before = ms; sum += i; }, ms);
  if (i % 9 === 0) clearTimeout(timer);
}
timers.tick(101);
print(sum, inOrder);
timers.reset();

fails(() => timers.tick(1));
fails(() => timers.runAll());
fails(() => timers.enable({ apis: ['setTimeout', 'nothing'] }));
fails(() => timers.enable({ apis: 'setTimeout' }));
fails(() => timers.enable({ now: -1 }));
timers.enable();
fails(() => timers.enable());
fails(() => timers.tick(-1));
fails(() => timers.setTime(-1));

(async () => {
  const value = timersPromises.setTimeout(50, 'value');
  const controller = new AbortController();
  const stopped = timersPromises.setTimeout(50, 'no', { signal: controller.signal });
  controller.abort(new Error('the reason'));
  await stopped.catch((e) => print(e.name, e.code, e.cause.message));
  timers.tick(50);
  print(await value);
  const wait = timersPromises.scheduler.wait(5);
  timers.tick(5);
  print(await wait);
  const immediate = timersPromises.setImmediate('immediate');
  timers.tick(0);
  print(await immediate);
  const signal = AbortSignal.timeout(7);
  timers.tick(6);
  print(signal.aborted);
  timers.tick(1);
  print(signal.aborted, signal.reason.name);
  const turns = timersPromises.setInterval(3, 'turn');
  for (let i = 0; i < 3; i++) {
    const next = turns.next();
    timers.tick(3);
    print(inspect(await next));
  }
  print(inspect(await turns.return()));
  timers.setTime(5000);
  print(Date.now());
  timers[Symbol.dispose]();
  print(Date.isMock, Date.now() > 1e12);
})();
