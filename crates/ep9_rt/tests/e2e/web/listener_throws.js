// A listener that throws (map M4 W6 piece P2 EVT): node reports it as an uncaught exception on
// the next tick (process 'uncaughtException', origin 'uncaughtException'); the other listeners
// and the code after dispatchEvent still run. A handleEvent object and an async listener report
// through a promise (after the jobs before them).
process.on('uncaughtException', (err, origin) => print('uncaught', err.message, origin));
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
// node runs the ticks behind a handled uncaught exception after the next immediate (it adds
// one), so a 1 ms timer can run before them in node; ep9 runs them at once. 100 ms keeps the
// order the same in both.
setTimeout(() => {
  print('timer: a second dispatch');
  t.dispatchEvent(new Event('foo'));
}, 100);
