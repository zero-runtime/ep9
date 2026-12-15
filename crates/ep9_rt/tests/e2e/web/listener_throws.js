// A listener that throws (map M4 W6 piece P2 EVT): node reports it as an uncaught exception on
// the next tick (process 'uncaughtException', origin 'uncaughtException'); the other listeners
// and the code after dispatchEvent still run. A handleEvent object and an async listener report
// through a promise (after the jobs before them).
// The second dispatch starts when the 5th report of the first one arrives, so its place in the
// output does not depend on time. (A 100 ms timer did: node runs the ticks behind a handled
// uncaught exception after the next immediate, and on a slow CI runner the timer ran first.)
let reports = 0;
process.on('uncaughtException', (err, origin) => {
  print('uncaught', err.message, origin);
  reports += 1;
  if (reports === 5) {
    setTimeout(() => {
      print('timer: a second dispatch');
      t.dispatchEvent(new Event('foo'));
    }, 0);
  }
});
process.on('unhandledRejection', () => print('unhandledRejection (not expected)'));
const t = new EventTarget();
t.addEventListener('foo', async () => { throw new Error('async fn'); }, { once: true });
t.addEventListener('foo', () => { throw new Error('sync fn'); }, { once: true });
t.addEventListener('foo', { handleEvent() { throw new Error('handleEvent'); } }, { once: true });
t.addEventListener('foo', { async handleEvent() { throw new Error('async handleEvent'); } }, { once: true });
t.addEventListener('foo', () => print('last listener runs'));
t.addEventListener('foo', () => Promise.reject(new Error('returned rejection')));
t.addEventListener('foo', () => ({ then: 5 }));
print('dispatch returns', t.dispatchEvent(new Event('foo')));
process.nextTick(() => print('a tick queued after the dispatch'));
Promise.resolve().then(() => print('a job queued after the dispatch'));
print('main ends');
