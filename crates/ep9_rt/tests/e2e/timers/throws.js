// stress-every: 1000
// A throw in a callback: the timer is over, an interval runs again, and the timers and immediates
// behind it run.
let n = 0;
process.on('uncaughtException', (e) => print('caught', e.message, t._destroyed, i._destroyed));
const t = setTimeout(() => {
  throw new Error('timer');
}, 1);
const i = setInterval(() => {
  if (++n === 3) {
    clearInterval(i);
    setTimeout(immediates, 1);
  }
  throw new Error(`interval ${n}`);
}, 1);
function immediates() {
  const m = setImmediate(() => {
    throw new Error('immediate');
  });
  setImmediate(() => {
    print('behind', m._destroyed, m._onImmediate, m.hasRef());
    setTimeout(others, 1);
  });
}
// What a program can put there in place of a function.
function others() {
  const bad = setTimeout(() => {}, 1);
  bad._onTimeout = 5;
  const none = setImmediate(() => {});
  none._onImmediate = 'text';
  setTimeout(() => print(bad._destroyed, none._destroyed), 5);
}
